//! The run watcher that settles a dispatched firing once its run ends. Split out of
//! scheduled_tasks/runner.rs (Wave F).

use super::*;

impl ScheduledTaskService {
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
        let store = Arc::clone(&self.store);
        let clock = Arc::clone(&self.clock);
        let watch_host = host.clone();
        let thread_id = firing.thread_id.clone();
        let handle = tokio::spawn(async move {
            let active_guard = active_run_guard;
            let mut tracked_run_id = initial_run_id;
            let mut seen_started = tracked_run_id.is_some();

            // Check immediately in case the run already settled before this task was polled.
            if let Some((succeeded, error)) = check_already_settled(
                watch_host.inner.store.as_ref(),
                &thread_id,
                &input_id,
                tracked_run_id.as_ref(),
            ) {
                finish_watched_run(
                    &watch_host,
                    &store,
                    &clock,
                    &firing,
                    tracked_run_id.as_ref(),
                    succeeded,
                    error,
                )
                .await;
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
                                        seen_started = true;
                                    }
                                    LogEvent::InputDelivered(delivered)
                                        if delivered.input_id == input_id =>
                                    {
                                        if tracked_run_id.is_none() {
                                            active_guard.set_run_id(&delivered.run_id);
                                            tracked_run_id = Some(delivered.run_id.clone());
                                            seen_started = true;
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
                                        let succeeded = finished.outcome == RunOutcome::Completed;
                                        let error = if succeeded {
                                            None
                                        } else {
                                            Some(finished.reason.clone().unwrap_or_else(|| {
                                                format!(
                                                    "run ended with outcome {}",
                                                    finished.outcome.as_str()
                                                )
                                            }))
                                        };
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
                                if let Some((succeeded, error)) = check_already_settled(
                                    watch_host.inner.store.as_ref(),
                                    &thread_id,
                                    &input_id,
                                    tracked_run_id.as_ref(),
                                ) {
                                    finish_watched_run(
                                        &watch_host,
                                        &store,
                                        &clock,
                                        &firing,
                                        tracked_run_id.as_ref(),
                                        succeeded,
                                        error,
                                    )
                                    .await;
                                    return;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                // Thread live channel closed; fall back to card/store inspection.
                                if let Some((succeeded, error)) = check_already_settled(
                                    watch_host.inner.store.as_ref(),
                                    &thread_id,
                                    &input_id,
                                    tracked_run_id.as_ref(),
                                ) {
                                    finish_watched_run(
                                        &watch_host,
                                        &store,
                                        &clock,
                                        &firing,
                                        tracked_run_id.as_ref(),
                                        succeeded,
                                        error,
                                    )
                                    .await;
                                }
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
                                    && let Some(fold) = watch_host.inner.store.fold(&thread_id)
                                    && fold.active_run_input_ids.contains(&input_id)
                                {
                                    if let Some(ref rid) = fold.active_run_id {
                                        active_guard.set_run_id(rid);
                                    }
                                    tracked_run_id = fold.active_run_id;
                                    seen_started = true;
                                }
                                if seen_started
                                    && card.active_run_id.is_none()
                                    && !matches!(
                                        card.status,
                                        ThreadStatus::Running | ThreadStatus::Queued
                                    )
                                {
                                    let (succeeded, error) = outcome_from_card(&card);
                                    finish_watched_run(
                                        &watch_host,
                                        &store,
                                        &clock,
                                        &firing,
                                        tracked_run_id.as_ref(),
                                        succeeded,
                                        error,
                                    )
                                    .await;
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
    let (reply_text, already_notified) = read_run_reply_and_notified(host, thread_id, run_id).await;
    let nothing_to_do = succeeded && reply_text.as_deref().is_some_and(quiet::is_silent_reply);
    let notify =
        should_notify_for_run(firing.notification_policy, succeeded, reply_text.as_deref());
    let notification_suppressed = Some(!notify);

    if notify && !already_notified && host.inner.store.card(thread_id).is_some() {
        let text = if succeeded {
            reply_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| clamp_chars(s, 400))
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
    let thread_store = host.inner.store.clone();
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || run_reply_and_notified(thread_store.as_ref(), &tid, &rid))
        .await
        .unwrap_or((None, false))
}
