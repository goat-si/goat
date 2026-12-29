//! The ticker and the dispatch of one firing into a bound or fresh thread. Split out of
//! scheduled_tasks/runner.rs (Wave F).

use super::thread_defaults::{resolve_gate_context, resolve_new_thread_defaults};
use super::*;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_host_ports::scheduled_tasks::TimerClaim;
use goat2_host_ports::scheduled_tasks::quiet_endings::is_first_failed_start;

/// A webhook delivery carried by a firing: its id (the firing id and input key) and the task and
/// routing the delivery was decided with. The firing goes on only while the stored task still
/// matches them (checked after the bot checks and before any side effect, under the store lock).
#[derive(Clone, Copy)]
pub(crate) struct WebhookFiring<'a> {
    pub(crate) delivery_id: &'a str,
    pub(crate) snapshot: &'a TaskRecord,
    pub(crate) routing: &'a goat2_host_ports::scheduled_tasks::StoredWebhookRouting,
}

pub(super) fn bot_target(host: &Host, task: &TaskRecord) -> Option<ThreadId> {
    let id = ThreadId::new(task.bound_thread_id.as_ref()?);
    host.is_bot_conversation(&id).then_some(id)
}

pub(super) async fn check_target(host: &Host, id: &ThreadId) -> Result<(), ScheduleError> {
    if host.bot_runtime().bot_writes_frozen(host) {
        return Err(ScheduleError::PermissionDenied(
            "Hub bot writes are frozen".into(),
        ));
    }
    crate::bot::output_allowed(host, id)
        .await
        .map_err(ScheduleError::PermissionDenied)?;
    crate::bot::output_still_valid(host, id).map_err(ScheduleError::PermissionDenied)
}

impl Runner {
    /// Never advance an archived copy or admit a bot firing across cutover.
    /// The ordinary claim still quarantines corrupt rows and runs unrelated
    /// timers while the Hub is unavailable. No store lock spans a quorum call.
    pub(super) async fn claim_due(
        &self,
        host: &Host,
        now: i64,
    ) -> Result<Vec<TaskRecord>, ScheduleError> {
        self.claim_due_gated(
            host,
            now,
            true,
            async |claim: &mut (dyn FnMut() + Send + '_),
                   release: &mut (dyn FnMut(&str) + Send + '_)| {
                host.bot_runtime()
                    .claim_bot_timers(host, claim, release)
                    .await
            },
        )
        .await
    }

    /// [Self::claim_due] with a stand-in Hub claim and no backoff, for tests that retry at once.
    #[cfg(test)]
    pub(crate) async fn claim_due_with(
        &self,
        host: &Host,
        now: i64,
        claim_bot_timers: impl AsyncFnOnce(
            &mut (dyn FnMut() + Send + '_),
            &mut (dyn FnMut(&str) + Send + '_),
        ) -> Result<(), String>,
    ) -> Result<Vec<TaskRecord>, ScheduleError> {
        self.claim_due_gated(host, now, false, claim_bot_timers)
            .await
    }

    /// `backoff`: the ticker's path. After a Hub claim fails, bot timers stay due without asking
    /// the Hub until [goat2_host_ports::scheduled_tasks::guards::HubClaimBackoff] allows it.
    pub(crate) async fn claim_due_gated(
        &self,
        host: &Host,
        now: i64,
        backoff: bool,
        claim_bot_timers: impl AsyncFnOnce(
            &mut (dyn FnMut() + Send + '_),
            &mut (dyn FnMut(&str) + Send + '_),
        ) -> Result<(), String>,
    ) -> Result<Vec<TaskRecord>, ScheduleError> {
        let pending = std::cell::RefCell::new(std::collections::BTreeMap::new());
        let mut claimed = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .claim_due_tasks_if(now, |task| {
                if let Some(id) = bot_target(host, task) {
                    pending.borrow_mut().insert(task.id.clone(), id);
                    false
                } else {
                    true
                }
            })?;
        let hub_claims = || {
            self.hub_claim_backoff()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
        };
        if backoff && !pending.borrow().is_empty() && hub_claims().blocked(now) {
            tracing::debug!("Hub timer claim waits after a failure; bot timers stay due");
            return Ok(claimed);
        }
        let mut allowed = std::collections::BTreeMap::new();
        for (key, id) in pending.into_inner() {
            match check_target(host, &id).await {
                Ok(()) => {
                    allowed.insert(key, id);
                }
                Err(err) => tracing::debug!(task_id = %key, %err, "Hub timer target unavailable"),
            }
        }
        if allowed.is_empty() {
            return Ok(claimed);
        }
        // Only the runtime knows when it can seal a timer claim. Until it calls
        // us the occurrence must remain due, even if another writer is active.
        let bots = std::sync::Mutex::new(None);
        let mut claim = || {
            let due = std::cell::RefCell::new(std::collections::BTreeMap::new());
            let tasks = self
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .claim_due_tasks_if(now, |task| {
                    let allow = allowed.get(&task.id).is_some_and(|id| {
                        task.bound_thread_id.as_deref() == Some(id.as_str())
                            && !host.bot_runtime().bot_writes_frozen(host)
                            && crate::bot::output_still_valid(host, id).is_ok()
                    });
                    if allow && let Some(at) = task.next_run_at_ms {
                        due.borrow_mut().insert(task.id.clone(), at);
                    }
                    allow
                });
            *bots.lock().unwrap_or_else(|p| p.into_inner()) = Some((tasks, due.into_inner()));
        };
        // A claim the Hub could not seal fired nothing. Make it due again and say why, so
        // the occurrence is retried and the failure shows on the routine (#6215).
        let mut release = |error: &str| {
            let claimed = bots.lock().unwrap_or_else(|p| p.into_inner());
            let Some((Ok(tasks), due)) = claimed.as_ref() else {
                return;
            };
            let claims: Vec<_> = tasks
                .iter()
                .filter_map(|t| Some(TimerClaim::new(t, *due.get(&t.id)?)))
                .collect();
            if claims.is_empty() {
                return;
            }
            let message = format!("The Hub could not confirm this run, so it stays due: {error}");
            match self
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .release_claimed_tasks(&claims, &message, now)
            {
                Ok(released) => tracing::warn!(released, %error, "Hub timer claim released"),
                Err(err) => {
                    tracing::error!(%err, %error, "cannot release an unsealed Hub timer claim")
                }
            }
        };
        let sealed = claim_bot_timers(&mut claim, &mut release).await;
        if backoff {
            hub_claims().record(now, sealed.is_ok());
        }
        let bots = bots
            .into_inner()
            .unwrap_or_else(|p| p.into_inner())
            .map(|(tasks, _)| tasks);
        if let Err(err) = &sealed {
            let phase = if bots.is_some() { "seal" } else { "admission" };
            tracing::warn!(phase, %err, "Hub timer claim failed");
        }
        // An uncertain seal must never be compensated by firing the old copy.
        match bots {
            Some(Ok(tasks)) if sealed.is_ok() => claimed.extend(tasks),
            Some(Err(err)) => tracing::warn!(%err, "Hub timer store claim failed"),
            None if sealed.is_ok() => {
                tracing::error!("Hub returned success without claiming timers")
            }
            _ => {}
        }
        Ok(claimed)
    }

    /// The routine still exists, its end has not come, and an automatic run was not given a later start since
    /// `claimed` was read. A manual run may start one that is off or whose start is ahead (`schedule run` in the
    /// terminal comes through the ticker, with that start already on the claimed record).
    fn check_still_runs(
        &self,
        store: &ScheduleStore,
        claimed: &TaskRecord,
        automatic: bool,
    ) -> Result<(), ScheduleError> {
        let id = &claimed.id;
        let task = store
            .get_task(id)?
            .ok_or_else(|| ScheduleError::NotFound(format!("scheduled task '{id}' was deleted")))?;
        let now_ms = self.now_ms();
        if automatic && task.starts_at_ms != claimed.starts_at_ms && !task.started_at(now_ms) {
            return Err(ScheduleError::PermissionDenied(
                goat2_host_ports::scheduled_tasks::starts::NOT_STARTED.to_owned(),
            ));
        }
        if task.expired_at(now_ms) {
            return Err(ScheduleError::PermissionDenied(
                goat2_host_ports::scheduled_tasks::expiry::EXPIRED.to_owned(),
            ));
        }
        Ok(())
    }

    pub(super) async fn ticker_loop(self: Arc<Self>, host: Host) {
        let mut last_maintenance_ms = self.now_ms();
        let mut error_backoff: Option<Duration> = None;
        loop {
            if host.is_shutting_down() {
                let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
                store.maintain(true);
                return;
            }

            // Register wakeup interest BEFORE querying the store so a concurrent create/update/poke
            // cannot slip between the query and sleeping.
            let notified = self.wake().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let now_ms = self.now_ms();
            if now_ms.saturating_sub(last_maintenance_ms) >= STORE_MAINTENANCE_INTERVAL_MS {
                let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
                store.maintain(true);
                last_maintenance_ms = now_ms;
            }

            // Before the claim: an expired routine is never due.
            let expired = self.expire_due();
            if let Err(err) = &expired {
                tracing::warn!(%err, "expired scheduled tasks were not turned off");
            }
            // The ticker wakes at least every [MAX_TICK_SLEEP], so an endpoint opens within that of its start.
            if let Err(err) = self.open_started() {
                tracing::warn!(%err, "webhook endpoints of started scheduled tasks were not opened");
            }
            let (earliest, first_end) = {
                let store = self.store().lock().unwrap_or_else(|p| p.into_inner());
                (store.earliest_next_run_ms(), store.earliest_expiry_ms())
            };

            let earliest = match earliest {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(%err, "scheduled tasks ticker failed to query earliest next_run_at_ms");
                    let backoff = next_tick_backoff(error_backoff);
                    error_backoff = Some(backoff);
                    tokio::select! {
                        _ = notified => {}
                        _ = tokio::time::sleep(backoff) => {}
                    }
                    continue;
                }
            };

            let now_ms = self.now_ms();
            if let Some(next_ms) = earliest
                && next_ms <= now_ms
            {
                #[cfg(test)]
                self.tick_claim_attempts().fetch_add(1, Ordering::SeqCst);
                let claim_result = self.claim_due(&host, now_ms).await;

                match claim_result {
                    Ok(claimed) if !claimed.is_empty() => {
                        error_backoff = None;
                        for task in claimed {
                            if host.is_shutting_down() {
                                return;
                            }
                            let svc = Arc::clone(&self);
                            let dispatch_host = host.clone();
                            let dispatch_handle = tokio::spawn(async move {
                                if let Err(err) =
                                    svc.dispatch_task(&dispatch_host, task, now_ms).await
                                {
                                    tracing::warn!(%err, "scheduled task dispatch failed");
                                }
                            });
                            host.track(&dispatch_handle);
                        }
                        continue;
                    }
                    Ok(_) => {
                        let backoff = next_tick_backoff(error_backoff);
                        error_backoff = Some(backoff);
                        tokio::select! {
                            _ = notified => {}
                            _ = tokio::time::sleep(backoff) => {}
                        }
                        continue;
                    }
                    Err(err) => {
                        tracing::warn!(%err, "scheduled tasks ticker failed to claim due tasks");
                        let backoff = next_tick_backoff(error_backoff);
                        error_backoff = Some(backoff);
                        tokio::select! {
                            _ = notified => {}
                            _ = tokio::time::sleep(backoff) => {}
                        }
                        continue;
                    }
                }
            }

            error_backoff = None;
            // After a failure the next ordinary wake-up tries again, not a past end at once.
            let next_end = expired.and(first_end).ok().flatten();
            let sleep_dur = match earliest.into_iter().chain(next_end).min() {
                Some(next_ms) => {
                    let delta_ms = next_ms.saturating_sub(now_ms).max(1) as u64;
                    Duration::from_millis(delta_ms).min(MAX_TICK_SLEEP)
                }
                None => MAX_TICK_SLEEP,
            };

            tokio::select! {
                _ = notified => {}
                _ = tokio::time::sleep(sleep_dur) => {}
            }
        }
    }

    /// Dispatch a single automatic (ticker) firing into its bound thread or a fresh top-level
    /// thread. Returns immediately once the input is admitted to the thread actor (never blocks
    /// on turn completion). A failure schedules a backoff retry.
    pub(crate) async fn dispatch_task(
        &self,
        host: &Host,
        task: TaskRecord,
        now_ms: i64,
    ) -> Result<RunNowOutcome, ScheduleError> {
        self.dispatch_task_inner(host, task, now_ms, None, true)
            .await
    }

    /// `webhook`: the webhook delivery this firing carries, with the task and routing it was
    /// decided with ([WebhookFiring]).
    pub(crate) async fn dispatch_task_inner(
        &self,
        host: &Host,
        task: TaskRecord,
        now_ms: i64,
        webhook: Option<WebhookFiring<'_>>,
        automatic: bool,
    ) -> Result<RunNowOutcome, ScheduleError> {
        if host.is_shutting_down() {
            return Err(ScheduleError::Internal("host is shutting down".to_owned()));
        }

        let guard = DispatchGuard::acquire(self.dispatching(), self.dispatch_done(), &task.id)
            .ok_or_else(|| {
                ScheduleError::Conflict(format!(
                    "scheduled task '{}' is already dispatching",
                    task.id
                ))
            })?;

        self.dispatch_task_with_guard(host, task, now_ms, webhook, guard, automatic)
            .await
    }

    /// Record a firing that failed before its run started. An automatic one reaches the phone, and `retry` says whether
    /// it is also tried again soon.
    pub(super) fn record_failed_firing(
        &self,
        host: &Host,
        task: &TaskRecord,
        now_ms: i64,
        failed_run: LastRunRecord,
        automatic: bool,
        retry: bool,
    ) {
        let thread = failed_run.thread_id.clone();
        let reason = failed_run.error.clone().unwrap_or_default();
        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        let recorded = store.record_dispatch_failed(&task.id, now_ms, failed_run, &reason);
        if automatic && retry {
            quiet::apply_failure_backoff(
                &mut store,
                &task.id,
                self.now_ms(),
                (&task.schedule, &task.timing),
            );
        }
        drop(store);
        // A failure that is not tried again soon is news each time, like that of a run. Without a record of earlier runs the
        // person is told once too often, never too seldom.
        let news = match &recorded {
            Ok(Some(task)) if retry => is_first_failed_start(&task.recent_runs),
            _ => true,
        };
        // Someone who started it by hand sees the refusal there. Without a thread the alert would lead nowhere.
        if automatic
            && news
            && let Some(thread) = thread
        {
            let end = RoutineEnd {
                title: &task.title,
                run_id: None,
                result: Err(&reason),
                important_updates: false,
            };
            super::watch::ring_routine(host, &ThreadId::new(thread), end);
        }
    }

    pub(super) async fn dispatch_task_with_guard(
        &self,
        host: &Host,
        task: TaskRecord,
        now_ms: i64,
        webhook: Option<WebhookFiring<'_>>,
        _guard: DispatchGuard,
        automatic: bool,
    ) -> Result<RunNowOutcome, ScheduleError> {
        let webhook_id = webhook.as_ref().map(|firing| firing.delivery_id);
        if host.is_shutting_down() {
            return Err(ScheduleError::Internal("host is shutting down".to_owned()));
        }
        // This gate also covers manual and webhook dispatches, including
        // side effects that run before actor admission (gate and team scripts).
        let _ticket = if let Some(id) = bot_target(host, &task) {
            let ticket = host
                .bot_admission()
                .enter(&host.options().data_dir)
                .map_err(ScheduleError::PermissionDenied)?;
            check_target(host, &id).await?;
            Some(ticket)
        } else {
            None
        };
        // A task deleted after its claim never fires (checked under the guard purge_wakes awaits).
        // A webhook firing also stops when the task no longer matches what the delivery was
        // decided with (switched trigger or delivery mode, rebound, gate or prompt changed).
        {
            let store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            if let Some(firing) = &webhook {
                if let Some(reason) =
                    Self::snapshot_drift(&store, firing.snapshot, firing.routing, self.now_ms())?
                {
                    return Err(ScheduleError::PermissionDenied(reason.to_owned()));
                }
            } else {
                self.check_still_runs(&store, &task, automatic)?;
            }
        }

        let firing_id = webhook_id
            .map(str::to_owned)
            .unwrap_or_else(|| crate::util::new_id("fire"));
        let requested_at = format_rfc3339_ms(now_ms);
        let mut effective_prompt = task.prompt.clone();
        let mut outer_gate_output: Option<String> = None;

        let mk_failed = |thread_id: Option<String>, err: &str| LastRunRecord {
            firing_id: firing_id.clone(),
            run_id: None,
            thread_id,
            status: "failed".to_owned(),
            dispatch_status: "failed".to_owned(),
            requested_at: requested_at.clone(),
            dispatched_at: None,
            completed_at: Some(format_rfc3339_ms(self.now_ms())),
            error: Some(err.to_owned()),
            notification_suppressed: None,
            nothing_to_do: None,
        };
        // Before anything runs: a task whose folder cannot be known fails, on its record.
        if let Err(err) = resolve_gate_context(host, &task) {
            let err_msg = err.to_string();
            self.record_failed_firing(
                host,
                &task,
                now_ms,
                mk_failed(None, &err_msg),
                automatic,
                true,
            );
            return Err(err);
        }

        // 0-token `gate_script` pre-check: runs BEFORE thread creation or LLM turn admission.
        if let Some(script) = task.gate_script.as_deref() {
            let (gate_cwd, effective_mode) = resolve_gate_context(host, &task)?;
            let decision =
                crate::gate_script::run_gate_script(crate::gate_script::GateExecutionRequest {
                    task_id: &task.id,
                    firing_id: &firing_id,
                    script,
                    cwd: std::path::Path::new(&gate_cwd),
                    timeout_ms: task.gate_timeout_ms,
                    effective_runtime_mode: &effective_mode,
                })
                .await;
            match decision {
                crate::gate_script::GateDecision::SkipNoop { .. } => {
                    let completed_at = Some(format_rfc3339_ms(self.now_ms()));
                    let noop_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: task.bound_thread_id.clone(),
                        status: "completed".to_owned(),
                        dispatch_status: "gate_skipped".to_owned(),
                        requested_at,
                        dispatched_at: None,
                        completed_at,
                        error: None,
                        notification_suppressed: Some(true),
                        nothing_to_do: Some(true),
                    };
                    let updated_task = {
                        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
                        store.record_gate_noop(&task.id, now_ms, noop_run)?
                    };
                    let view = updated_task
                        .map(|t| t.to_view())
                        .unwrap_or_else(|| task.to_view());
                    return Ok(RunNowOutcome {
                        scheduled_task_id: task.id,
                        firing_id,
                        thread_id: task.bound_thread_id.unwrap_or_default(),
                        link: None,
                        run_id: None,
                        dispatch_status: "gate_skipped".to_owned(),
                        task: view,
                    });
                }
                crate::gate_script::GateDecision::Failed { error } => {
                    let failed_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: task.bound_thread_id.clone(),
                        status: "failed".to_owned(),
                        dispatch_status: "gate_failed".to_owned(),
                        requested_at,
                        dispatched_at: None,
                        completed_at: Some(format_rfc3339_ms(self.now_ms())),
                        error: Some(error.clone()),
                        notification_suppressed: None,
                        nothing_to_do: None,
                    };
                    self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
                    // Terminal and before admission: a webhook delivery is finished as failed
                    // instead of retried (Internal means "maybe admitted, reconcile and retry").
                    return Err(ScheduleError::InvalidRequest(error));
                }
                crate::gate_script::GateDecision::Proceed { output } => {
                    // The script may have run past the routine's end, or a later start came meanwhile.
                    self.check_still_runs(
                        &self.store().lock().unwrap_or_else(|p| p.into_inner()),
                        &task,
                        automatic,
                    )?;
                    outer_gate_output = output;
                }
            }
        }

        // Declarative team routine dispatch (`goat-team-routine/v1\n...` or `team-routine:<id>`).
        // Resolve from the unmodified `task.prompt` so outer `gate_script` stdout never corrupts
        // the team routine reference or inline JSON/TOML body; forward stdout into `{{gate.output}}`.
        if let Some(team_spec) = crate::team_routines::resolve_team_routine_from_prompt(
            &host.options().data_dir,
            &task.prompt,
        )? {
            let (team_cwd, effective_mode) = resolve_gate_context(host, &task)?;
            let record = crate::team_routines::TeamRoutineExecutor::execute_with_gate_output(
                self,
                host,
                &team_spec,
                &task.id,
                &firing_id,
                std::path::Path::new(&team_cwd),
                &effective_mode,
                outer_gate_output,
            )
            .await?;
            let completed_at = Some(format_rfc3339_ms(self.now_ms()));
            return match record.status {
                crate::team_routines::TeamRoutineRunStatus::GateSkipped => {
                    let noop_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: task.bound_thread_id.clone(),
                        status: "completed".to_owned(),
                        dispatch_status: "gate_skipped".to_owned(),
                        requested_at,
                        dispatched_at: None,
                        completed_at,
                        error: None,
                        notification_suppressed: Some(true),
                        nothing_to_do: Some(true),
                    };
                    let updated_task = {
                        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
                        store.record_gate_noop(&task.id, now_ms, noop_run)?
                    };
                    let view = updated_task
                        .map(|t| t.to_view())
                        .unwrap_or_else(|| task.to_view());
                    Ok(RunNowOutcome {
                        scheduled_task_id: task.id,
                        firing_id,
                        thread_id: task.bound_thread_id.unwrap_or_default(),
                        link: None,
                        run_id: None,
                        dispatch_status: "gate_skipped".to_owned(),
                        task: view,
                    })
                }
                crate::team_routines::TeamRoutineRunStatus::Succeeded => {
                    let ok_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: task.bound_thread_id.clone(),
                        status: "completed".to_owned(),
                        dispatch_status: "accepted".to_owned(),
                        requested_at,
                        dispatched_at: completed_at.clone(),
                        completed_at,
                        error: None,
                        notification_suppressed: None,
                        nothing_to_do: None,
                    };
                    let updated_task = {
                        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
                        store.record_gate_noop(&task.id, now_ms, ok_run)?
                    };
                    let view = updated_task
                        .map(|t| t.to_view())
                        .unwrap_or_else(|| task.to_view());
                    let outcome = RunNowOutcome {
                        scheduled_task_id: task.id,
                        firing_id,
                        thread_id: task.bound_thread_id.unwrap_or_default(),
                        link: None,
                        run_id: None,
                        dispatch_status: "accepted".to_owned(),
                        task: view,
                    };
                    note_routine_fired(host, &outcome, &task.title, webhook_id, automatic);
                    Ok(outcome)
                }
                crate::team_routines::TeamRoutineRunStatus::Failed => {
                    let err_msg = record
                        .error
                        .unwrap_or_else(|| "declarative team routine failed".to_owned());
                    let failed_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: task.bound_thread_id.clone(),
                        status: "failed".to_owned(),
                        dispatch_status: "failed".to_owned(),
                        requested_at,
                        dispatched_at: None,
                        completed_at,
                        error: Some(err_msg.clone()),
                        notification_suppressed: None,
                        nothing_to_do: None,
                    };
                    // Backoff starts the whole DAG again, including any reports already sent.
                    let partial_success = record
                        .steps
                        .iter()
                        .any(|step| step.status == crate::team_routines::TeamStepStatus::Succeeded);
                    self.record_failed_firing(
                        host,
                        &task,
                        now_ms,
                        failed_run,
                        automatic,
                        !partial_success,
                    );
                    Err(ScheduleError::InvalidRequest(err_msg))
                }
            };
        }

        if let Some(out) = outer_gate_output {
            let nonce = uuid::Uuid::new_v4().simple().to_string();
            effective_prompt =
                crate::gate_script::append_framed_gate_output(&effective_prompt, &out, &nonce);
        }

        let is_fresh_thread = task.bound_thread_id.is_none();

        // Resolve target thread (either existing bound thread or create a new top-level User thread).
        let (target_tid, bound_thread_id_update) = match &task.bound_thread_id {
            Some(bound_id) => {
                let tid = ThreadId::new(bound_id.clone());
                let bound = host.store().card(&tid);
                if bound.is_none() {
                    let err_msg = "bound thread not found";
                    let failed_run = mk_failed(Some(bound_id.clone()), err_msg);
                    self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
                    return Err(ScheduleError::NotFound(format!(
                        "bound thread '{}' not found",
                        bound_id
                    )));
                }
                if crate::bot::registry::bot_of_thread(host, &tid)
                    .is_some_and(|b| b.archived_at.is_some())
                {
                    let err_msg = "bound bot is archived";
                    let failed_run = mk_failed(Some(bound_id.clone()), err_msg);
                    self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
                    return Err(ScheduleError::PermissionDenied(
                        "bound bot is archived; restore the bot before running this scheduled task"
                            .to_owned(),
                    ));
                }
                // #7240: a routine never runs an archived thread; the skipped firing is recorded.
                if bound.is_some_and(|c| c.archived_at.is_some()) {
                    let err_msg = "bound thread is archived";
                    let failed_run = mk_failed(Some(bound_id.clone()), err_msg);
                    self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
                    return Err(ScheduleError::PermissionDenied(
                        "bound thread is archived; unarchive it before running this scheduled task"
                            .to_owned(),
                    ));
                }
                (tid, None)
            }
            None => {
                if host
                    .provider_registry()
                    .current()
                    .as_deref()
                    .is_none_or(|l| !goat2_host_core::providers::list_settled(l))
                {
                    let _ = host
                        .providers_ready(goat2_host_core::providers::FIRST_LIST_WAIT)
                        .await;
                    // The wait is long enough for the end to come or a later start to be set.
                    self.check_still_runs(
                        &self.store().lock().unwrap_or_else(|p| p.into_inner()),
                        &task,
                        automatic,
                    )?;
                }
                let (cwd, selection, runtime_mode, project_id) =
                    match resolve_new_thread_defaults(host, &task) {
                        Ok(resolved) => resolved,
                        Err(err) => {
                            let err_msg = err.to_string();
                            let failed_run = mk_failed(None, &err_msg);
                            self.record_failed_firing(
                                host, &task, now_ms, failed_run, automatic, true,
                            );
                            return Err(err);
                        }
                    };
                let title = clamp_chars(&task.title, CARD_TITLE_MAX_CHARS);
                let deterministic_target = webhook_id.map(|id| ThreadId::new(format!("thr-{id}")));
                let card = create_thread(
                    host,
                    deterministic_target,
                    NewThread {
                        kind: ThreadKind::User,
                        title,
                        bot_id: None,
                        parent: None,
                        launched_by: None,
                        side_chat_of: None,
                        engine: engine_config(&selection, runtime_mode, cwd),
                        project_id,
                        bot_work_kind: None,
                    },
                )
                .map_err(|err| {
                    let err_msg = format!("failed to create scheduled thread: {err}");
                    let failed_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: None,
                        status: "failed".to_owned(),
                        dispatch_status: "failed".to_owned(),
                        requested_at: requested_at.clone(),
                        dispatched_at: None,
                        completed_at: Some(format_rfc3339_ms(self.now_ms())),
                        error: Some(err_msg.clone()),
                        notification_suppressed: None,
                        nothing_to_do: None,
                    };
                    self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
                    ScheduleError::Internal(err_msg)
                })?;

                let tid = card.id;
                let persist_bound = if task.fresh_session {
                    Some(tid.as_str().to_owned())
                } else {
                    None
                };
                (tid, persist_bound)
            }
        };

        if let Some(delivery_id) = webhook_id {
            self.store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .webhook_target(delivery_id, target_tid.as_str())?;
        }

        // The prompt carries what the server sent.
        if let StoredSchedule::McpEvent { server, .. } = &task.schedule
            && let Err(refusal) = host.admit_server_data(&target_tid, server)
        {
            let err_msg = refusal.message();
            let failed_run = mk_failed(Some(target_tid.as_str().to_owned()), &err_msg);
            self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
            return Err(ScheduleError::PermissionDenied(err_msg));
        }

        // Track this firing before sending `Msg::Input` so any immediate tool call on a fresh
        // scheduled thread is immediately recognized as a scheduled task run.
        let active_run_guard = ActiveRunGuard::register(
            self.active_runs(),
            task.id.clone(),
            firing_id.clone(),
            target_tid.clone(),
            is_fresh_thread,
            webhook_id.is_some(),
        );

        // Subscribe to thread events and card updates BEFORE sending Msg::Input so we cannot
        // miss a fast completion.
        let card_rx = host.cards_tx().subscribe();
        let (live_rx, _) = host.watch(&target_tid);

        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: effective_prompt,
            attachments: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: firing_id.clone(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };

        let (tx, rx) = oneshot::channel();
        // B-14: a fresh-session task's later runs start a new provider session in its thread (its
        // first run already has one in the thread it just made).
        let msg = if task.fresh_session && !is_fresh_thread {
            Msg::FreshSessionInput(input, tx)
        } else {
            Msg::Input(input, tx)
        };
        if !host.send(&target_tid, msg) {
            let err_msg = format!("thread '{}' actor unavailable", target_tid);
            let failed_run = LastRunRecord {
                firing_id: firing_id.clone(),
                run_id: None,
                thread_id: Some(target_tid.as_str().to_owned()),
                status: "failed".to_owned(),
                dispatch_status: "failed".to_owned(),
                requested_at,
                dispatched_at: None,
                completed_at: Some(format_rfc3339_ms(self.now_ms())),
                error: Some(err_msg.clone()),
                notification_suppressed: None,
                nothing_to_do: None,
            };
            self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
            return Err(ScheduleError::Internal(err_msg));
        }

        let ack: InputAck = match rx.await {
            Ok(Ok(ack)) => ack,
            Ok(Err(refusal)) => {
                let err_msg = format!("input refused: {}", refusal.message);
                let failed_run = LastRunRecord {
                    firing_id: firing_id.clone(),
                    run_id: None,
                    thread_id: Some(target_tid.as_str().to_owned()),
                    status: "failed".to_owned(),
                    dispatch_status: "failed".to_owned(),
                    requested_at,
                    dispatched_at: None,
                    completed_at: Some(format_rfc3339_ms(self.now_ms())),
                    error: Some(err_msg.clone()),
                    notification_suppressed: None,
                    nothing_to_do: None,
                };
                self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
                return Err(if refusal.code == crate::api::Reason::ThreadRunning {
                    ScheduleError::Conflict(err_msg)
                } else {
                    ScheduleError::PermissionDenied(err_msg)
                });
            }
            Err(_) => {
                let err_msg = "thread actor stopped before admitting scheduled input".to_owned();
                let failed_run = LastRunRecord {
                    firing_id: firing_id.clone(),
                    run_id: None,
                    thread_id: Some(target_tid.as_str().to_owned()),
                    status: "failed".to_owned(),
                    dispatch_status: "failed".to_owned(),
                    requested_at,
                    dispatched_at: None,
                    completed_at: Some(format_rfc3339_ms(self.now_ms())),
                    error: Some(err_msg.clone()),
                    notification_suppressed: None,
                    nothing_to_do: None,
                };
                self.record_failed_firing(host, &task, now_ms, failed_run, automatic, true);
                return Err(ScheduleError::Internal(err_msg));
            }
        };

        active_run_guard.set_input_and_run(&ack.input_id, ack.run_id.as_ref());

        let dispatched_at = Some(format_rfc3339_ms(self.now_ms()));
        let run_id_str = ack.run_id.as_ref().map(|r| r.as_str().to_owned());
        let last_run = LastRunRecord {
            firing_id: firing_id.clone(),
            run_id: run_id_str.clone(),
            thread_id: Some(target_tid.as_str().to_owned()),
            status: "running".to_owned(),
            dispatch_status: "accepted".to_owned(),
            requested_at,
            dispatched_at,
            completed_at: None,
            error: None,
            notification_suppressed: None,
            nothing_to_do: None,
        };

        let updated_task = {
            let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            store.record_dispatch_started(&task.id, now_ms, bound_thread_id_update, last_run)?
        };

        // Spawn lightweight completion watcher tracked by Host so shutdown aborts it cleanly.
        self.spawn_run_watcher(
            host,
            WatchedFiring {
                task_id: task.id.clone(),
                task_title: task.title.clone(),
                notification_policy: task.notification_policy,
                firing_id: firing_id.clone(),
                thread_id: target_tid.clone(),
                automatic,
                fired_with: (task.schedule.clone(), task.timing.clone()),
            },
            ack.input_id,
            ack.run_id,
            live_rx,
            card_rx,
            active_run_guard,
        );

        let view = updated_task
            .map(|t| t.to_view())
            .unwrap_or_else(|| task.to_view());

        let link = host
            .store()
            .card(&target_tid)
            .map(|card| format!("[{}](goat-thread://v1/{})", card.title, card.id));

        let outcome = RunNowOutcome {
            scheduled_task_id: task.id,
            firing_id,
            thread_id: target_tid.as_str().to_owned(),
            link,
            run_id: run_id_str,
            dispatch_status: "accepted".to_owned(),
            task: view,
        };
        note_routine_fired(host, &outcome, &task.title, webhook_id, automatic);
        Ok(outcome)
    }
}

/// Outbound webhooks (B-07): a firing that reached its thread or ran its team routine.
fn note_routine_fired(
    host: &Host,
    outcome: &RunNowOutcome,
    title: &str,
    webhook_id: Option<&str>,
    automatic: bool,
) {
    let trigger = if webhook_id.is_some() {
        "webhook"
    } else if automatic {
        "schedule"
    } else {
        "manual"
    };
    host.outbound_webhooks()
        .routine_fired(crate::gateway::outbound_webhooks::RoutineFiring {
            task_id: &outcome.scheduled_task_id,
            task_name: title,
            firing_id: &outcome.firing_id,
            thread_id: &outcome.thread_id,
            run_id: outcome.run_id.as_deref(),
            dispatch_status: &outcome.dispatch_status,
            trigger,
        });
}
