//! The run watcher that settles a dispatched firing once its run ends. Split out of
//! scheduled_tasks/runner.rs (Wave F).

use super::*;

impl Runner {
    #[allow(clippy::too_many_arguments)] // reason: one watcher task owns the firing, its input, run id and both live receivers; a struct would only rename them
    pub(super) fn spawn_run_watcher(
        &self,
        host: &Host,
        firing: WatchedFiring,
        input_id: InputId,
        initial_run_id: Option<RunId>,
        mut live_rx: broadcast::Receiver<ThreadLive>,
        mut card_rx: broadcast::Receiver<CardUpdate>,
        active_run_guard: ActiveRunGuard,
    ) {
        let store = Arc::clone(self.store());
        let clock = Arc::clone(self.clock());
        let watch_host = host.clone();
        let thread_id = firing.thread_id.clone();
        let handle = tokio::spawn(async move {
            let active_guard = active_run_guard;
            let mut tracked_run_id = initial_run_id;

            // A Followup can finish before its RunStarted reaches us. Never use a
            // thread-wide outcome with no run id for a firing that actually ran.
            let settle_from_store = async |tracked: Option<&RunId>| {
                let Some((mut succeeded, mut error)) = check_already_settled(
                    watch_host.store().as_ref(),
                    &thread_id,
                    &input_id,
                    tracked,
                ) else {
                    return false;
                };
                let mut run_id = tracked.cloned();
                if run_id.is_none() {
                    let log = watch_host.store().clone();
                    let thread = thread_id.clone();
                    let input = input_id.clone();
                    if let Ok(Some(finished)) = tokio::task::spawn_blocking(move || {
                        finished_input(log.as_ref(), &thread, &input)
                    })
                    .await
                    {
                        (succeeded, error) = finish_outcome(&finished);
                        run_id = Some(finished.run_id);
                    }
                }
                finish_watched_run(
                    &watch_host,
                    &store,
                    &clock,
                    &firing,
                    run_id.as_ref(),
                    succeeded,
                    error,
                )
                .await;
                true
            };
            if settle_from_store(tracked_run_id.as_ref()).await {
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
                                                &store,
                                                &clock,
                                                &firing,
                                                tracked_run_id.as_ref(),
                                                false,
                                                Some(
                                                    "scheduled input delivery was refused"
                                                        .to_owned(),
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
                                            &store,
                                            &clock,
                                            &firing,
                                            tracked_run_id.as_ref(),
                                            false,
                                            Some("scheduled input was cancelled".to_owned()),
                                        )
                                        .await;
                                        return;
                                    }
                                    LogEvent::RunFinished(finished)
                                        if tracked_run_id.as_ref() == Some(&finished.run_id) =>
                                    {
                                        let (succeeded, error) = finish_outcome(finished);
                                        finish_watched_run(
                                            &watch_host,
                                            &store,
                                            &clock,
                                            &firing,
                                            Some(&finished.run_id),
                                            succeeded,
                                            error,
                                        )
                                        .await;
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            Ok(_) => {}
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                if settle_from_store(tracked_run_id.as_ref()).await {
                                    return;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                settle_from_store(tracked_run_id.as_ref()).await;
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
                                    &store,
                                    &clock,
                                    &firing,
                                    tracked_run_id.as_ref(),
                                    false,
                                    Some("target thread was deleted".to_owned()),
                                )
                                .await;
                                return;
                            }
                            Ok(CardUpdate::Changed(card) | CardUpdate::Refreshed(card))
                                if card.id == thread_id =>
                            {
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
                                    && settle_from_store(tracked_run_id.as_ref()).await
                                {
                                    return;
                                }
                            }
                            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => return,
                        }
                    }
                }
            }
        });
        host.track(&handle);
    }
}

fn finish_outcome(finished: &goat2_contracts::RunFinished) -> (bool, Option<String>) {
    let succeeded = finished.outcome == RunOutcome::Completed;
    let error = (!succeeded).then(|| {
        finished
            .reason
            .clone()
            .unwrap_or_else(|| format!("run ended with outcome {}", finished.outcome.as_str()))
    });
    (succeeded, error)
}

/// Match a missed start to its own finish, even if a later run has changed the card.
/// Read backwards only to the firing's input. Runs on one thread do not overlap.
fn finished_input(
    store: &dyn goat2_host_store::ThreadStore,
    thread: &ThreadId,
    input: &InputId,
) -> Option<goat2_contracts::RunFinished> {
    use goat2_host_ports::scheduled_tasks::run_log::RUN_READ_PAGE;
    let mut before = store.last_seq(thread)?.saturating_add(1);
    let mut finished = None;
    loop {
        let (lines, more, first) = store.read_page_cursor(thread, before, RUN_READ_PAGE).ok()?;
        for line in lines.into_iter().rev() {
            let run = match line.event {
                LogEvent::RunFinished(end) => {
                    finished = Some(end);
                    continue;
                }
                LogEvent::RunStarted(start) if start.input_ids.contains(input) => start.run_id,
                LogEvent::InputDelivered(d) if &d.input_id == input => d.run_id,
                LogEvent::InputAccepted(a) if &a.input_id == input => return None,
                _ => continue,
            };
            return finished.filter(|end| end.run_id == run);
        }
        before = first.filter(|seq| more && *seq < before)?;
    }
}

pub(super) async fn finish_watched_run(
    host: &Host,
    store: &Arc<Mutex<ScheduleStore>>,
    clock: &ScheduleClock,
    firing: &WatchedFiring,
    run_id: Option<&RunId>,
    succeeded: bool,
    error: Option<String>,
) {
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
    let nothing_to_do = succeeded && reply_text.as_deref().is_some_and(quiet::is_silent_reply);
    let notify =
        should_notify_for_run(firing.notification_policy, succeeded, reply_text.as_deref());
    let notification_suppressed = Some(!notify);

    if notify && !already_notified && host.store().card(thread_id).is_some() {
        let text = if succeeded {
            reply_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if bot {
                        s.to_owned()
                    } else {
                        clamp_chars(s, 400)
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
            stall: None,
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
    if nothing_to_do {
        quiet::keep_read_after_silent_run(host, thread_id, firing_id, run_id).await;
    }

    let finished_at_ms = (clock)();
    let mut guard = store.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(err) = guard.record_run_settled(
        task_id,
        firing_id,
        run_id.map(RunId::as_str),
        RunSettlement {
            succeeded,
            nothing_to_do,
            finished_at_ms,
            error,
            notification_suppressed,
        },
    ) {
        tracing::warn!(task_id, firing_id, %err, "failed to record scheduled task run completion");
    }
    if !succeeded && firing.automatic {
        let (schedule, timing) = &firing.fired_with;
        quiet::apply_failure_backoff(&mut guard, task_id, finished_at_ms, (schedule, timing));
    }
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
        let recovered = finished_input(&store, &thread, &InputId::new("routine")).unwrap();
        assert_eq!(recovered.run_id, RunId::new("routine"));
        assert_eq!(recovered.outcome, RunOutcome::Completed);
        assert!(finished_input(&store, &thread, &InputId::new("other")).is_none());
    }
}
