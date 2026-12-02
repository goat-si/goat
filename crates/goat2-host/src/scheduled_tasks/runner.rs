//! Background ticker loop, CRUD service API, and non-blocking Host dispatch runner
//! for scheduled tasks.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::limits::CARD_TITLE_MAX_CHARS;
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    DeliveryOutcome, InputId, InputMode, InputSource, LatestRunOutcome, LogEvent, ModelSelection,
    ProjectId, ProviderInstanceId, RunId, RunOutcome, ThreadId, ThreadKind, ThreadStatus,
};
use tokio::sync::{Notify, broadcast, oneshot};

use crate::api::{CardUpdate, ThreadLive};
use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput};
use crate::core::commands::{
    DEFAULT_CODEX_MODEL, DEFAULT_RUNTIME_MODE, NewThread, create_thread, engine_config,
};

use super::store::ScheduleStore;
use super::time::{compute_next_run_ms, format_rfc3339_ms};
use super::{
    CreateTaskRequest, DEFAULT_DELIVERIES_LIMIT, LastRunRecord, LastRunStatus, NewWebhookDelivery,
    RunNowOutcome, ScheduleClock, ScheduleError, StoredNotificationPolicy, StoredSchedule,
    TaskRecord, TaskView, UpdateTaskRequest, WebhookDeliveryRecord, WebhookDeliveryView,
    digest_webhook_secret, system_clock,
};

/// Upper bound on ticker sleep duration so injected clocks or external wakeups never stall long.
const MAX_TICK_SLEEP: Duration = Duration::from_secs(5);
/// Interval between periodic non-blocking SQLite vacuum + WAL checkpoint passes.
const STORE_MAINTENANCE_INTERVAL_MS: i64 = 5 * 60 * 1000;

/// Host-owned scheduled task registry, persistence facade, and background runner.
pub struct ScheduledTaskService {
    store: Arc<Mutex<ScheduleStore>>,
    clock: ScheduleClock,
    wake: Arc<Notify>,
    dispatching: Arc<Mutex<HashSet<String>>>,
}

impl ScheduledTaskService {
    /// Open a persistent service backed by `<data_dir>/scheduled-tasks.sqlite`.
    pub fn open(data_dir: &Path, clock: Option<ScheduleClock>) -> Result<Arc<Self>, ScheduleError> {
        let clock = clock.unwrap_or_else(system_clock);
        let mut store = ScheduleStore::open(data_dir)?;
        let _ = store.settle_stale_running((clock)())?;
        Ok(Arc::new(Self {
            store: Arc::new(Mutex::new(store)),
            clock,
            wake: Arc::new(Notify::new()),
            dispatching: Arc::new(Mutex::new(HashSet::new())),
        }))
    }

    /// Create an isolated in-memory service (for unit tests).
    pub fn in_memory(clock: Option<ScheduleClock>) -> Result<Arc<Self>, ScheduleError> {
        let store = ScheduleStore::open_in_memory()?;
        Ok(Arc::new(Self {
            store: Arc::new(Mutex::new(store)),
            clock: clock.unwrap_or_else(system_clock),
            wake: Arc::new(Notify::new()),
            dispatching: Arc::new(Mutex::new(HashSet::new())),
        }))
    }

    /// Current Unix epoch milliseconds from the configured clock.
    pub fn now_ms(&self) -> i64 {
        (self.clock)()
    }

    /// Wake the background ticker immediately (useful after mutations or advancing a test clock).
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    /// Persist a new scheduled task immediately and wake the ticker without blocking on any turn.
    pub fn create_task(&self, req: CreateTaskRequest) -> Result<TaskView, ScheduleError> {
        let project_id = req.project_id.trim();
        if project_id.is_empty() {
            return Err(ScheduleError::InvalidRequest(
                "projectId must be non-empty".to_owned(),
            ));
        }
        let title = req.title.trim();
        if title.is_empty() {
            return Err(ScheduleError::InvalidRequest(
                "title must be non-empty".to_owned(),
            ));
        }
        let prompt = req.prompt.trim();
        if prompt.is_empty() {
            return Err(ScheduleError::InvalidRequest(
                "prompt must be non-empty".to_owned(),
            ));
        }

        let bound_thread_id = req
            .bound_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if req.notification_policy == StoredNotificationPolicy::ImportantUpdates
            && bound_thread_id.is_none()
            && !req.fresh_session
        {
            return Err(ScheduleError::InvalidRequest(
                "notificationPolicy 'important_updates' requires a boundThreadId or freshSession"
                    .to_owned(),
            ));
        }

        let mut schedule = req.schedule.validate_and_normalize()?;
        let is_webhook = schedule.is_webhook();

        let (webhook_token, webhook_secret_digest, webhook_signature_secret_ref) = if is_webhook {
            let token = crate::util::new_token();
            let secret_digest = req
                .webhook_secret
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(digest_webhook_secret);
            let mut secret_ref = req
                .webhook_signature_secret_ref
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);

            if let Some(sig) = schedule.webhook_signature_mut() {
                if let Some(ref_val) = &secret_ref {
                    sig.secret_ref = Some(ref_val.clone());
                } else if let Some(sig_ref) = sig
                    .secret_ref
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    secret_ref = Some(sig_ref.to_owned());
                    sig.secret_ref = secret_ref.clone();
                } else {
                    sig.secret_ref = None;
                }
                if secret_digest.is_some() || secret_ref.is_some() {
                    sig.secret_set = true;
                }
            }

            (Some(token), secret_digest, secret_ref)
        } else {
            (None, None, None)
        };

        let now_ms = self.now_ms();
        let next_run_at_ms = if req.enabled {
            compute_next_run_ms(&schedule, now_ms)
        } else {
            None
        };

        let record = TaskRecord {
            id: crate::util::new_id("sched"),
            project_id: project_id.to_owned(),
            title: title.to_owned(),
            prompt: prompt.to_owned(),
            enabled: req.enabled,
            bound_thread_id,
            fresh_session: req.fresh_session,
            schedule,
            notification_policy: req.notification_policy,
            next_run_at_ms,
            last_run_status: LastRunStatus::Never,
            last_run: None,
            recent_runs: Vec::new(),
            last_run_error: None,
            run_count: 0,
            last_run_at_ms: None,
            webhook_token,
            webhook_secret_digest,
            webhook_signature_secret_ref,
            creator_model_selection: req.creator_model_selection,
            creator_runtime_mode: req.creator_runtime_mode,
            creator_cwd: req
                .creator_cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };

        {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            store.insert_task(&record)?;
        }
        self.poke();
        Ok(record.to_view())
    }

    /// List scheduled tasks, optionally filtered by `project_id`.
    pub fn list_tasks(&self, project_id: Option<&str>) -> Result<Vec<TaskView>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        let rows = store.list_tasks(project_id)?;
        Ok(rows.iter().map(TaskRecord::to_view).collect())
    }

    /// Fetch the full persisted `TaskRecord` by ID.
    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        store.get_task(id)
    }

    /// Fetch a public `TaskView` by ID.
    pub fn get_task_view(&self, id: &str) -> Result<Option<TaskView>, ScheduleError> {
        Ok(self.get_task(id)?.map(|r| r.to_view()))
    }

    /// Partially update an existing scheduled task, preserving omitted fields.
    pub fn update_task(&self, req: UpdateTaskRequest) -> Result<TaskView, ScheduleError> {
        let now_ms = self.now_ms();
        let updated = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let existing = store.get_task(&req.id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{}' not found", req.id))
            })?;

            if let Some(caller_pid) = req.caller_project_id.as_deref()
                && existing.project_id != caller_pid
            {
                return Err(ScheduleError::PermissionDenied(format!(
                    "scheduled task '{}' belongs to a different project",
                    req.id
                )));
            }

            let next_title = match req.title {
                Some(t) => {
                    let trimmed = t.trim();
                    if trimmed.is_empty() {
                        return Err(ScheduleError::InvalidRequest(
                            "title must be non-empty".to_owned(),
                        ));
                    }
                    trimmed.to_owned()
                }
                None => existing.title.clone(),
            };

            let next_prompt = match req.prompt {
                Some(p) => {
                    let trimmed = p.trim();
                    if trimmed.is_empty() {
                        return Err(ScheduleError::InvalidRequest(
                            "prompt must be non-empty".to_owned(),
                        ));
                    }
                    trimmed.to_owned()
                }
                None => existing.prompt.clone(),
            };

            let next_enabled = req.enabled.unwrap_or(existing.enabled);
            let next_fresh_session = req.fresh_session.unwrap_or(existing.fresh_session);
            let next_policy = req
                .notification_policy
                .unwrap_or(existing.notification_policy);

            let explicit_unbind = matches!(req.bound_thread_id, Some(None));
            let next_bound_thread_id = match req.bound_thread_id {
                None => existing.bound_thread_id.clone(),
                Some(None) => None,
                Some(Some(tid)) => {
                    let trimmed = tid.trim();
                    if trimmed.is_empty() {
                        return Err(ScheduleError::InvalidRequest(
                            "boundThreadId must be non-empty when provided".to_owned(),
                        ));
                    }
                    Some(trimmed.to_owned())
                }
            };

            if explicit_unbind && next_policy == StoredNotificationPolicy::ImportantUpdates {
                return Err(ScheduleError::InvalidRequest(
                    "cannot unbind a scheduled task with notificationPolicy 'important_updates' unless notificationPolicy is changed to 'all_runs' or 'failed_runs_only'".to_owned(),
                ));
            }
            if req.notification_policy == Some(StoredNotificationPolicy::ImportantUpdates)
                && next_bound_thread_id.is_none()
                && !next_fresh_session
            {
                return Err(ScheduleError::InvalidRequest(
                    "notificationPolicy 'important_updates' requires a boundThreadId or freshSession"
                        .to_owned(),
                ));
            }

            let was_webhook = existing.schedule.is_webhook();
            let schedule_replaced = req.schedule.is_some();
            let mut next_schedule = match req.schedule {
                Some(sched) => sched.validate_and_normalize()?,
                None => existing.schedule.clone(),
            };

            if schedule_replaced
                && let (
                    StoredSchedule::Webhook {
                        filters: old_filters,
                        dedupe: old_dedupe,
                        ..
                    },
                    StoredSchedule::Webhook {
                        filters: new_filters,
                        dedupe: new_dedupe,
                        ..
                    },
                ) = (&existing.schedule, &mut next_schedule)
            {
                if req.preserve_webhook_filters && new_filters.is_none() {
                    *new_filters = old_filters.clone();
                }
                if req.preserve_webhook_dedupe && new_dedupe.is_none() {
                    *new_dedupe = old_dedupe.clone();
                }
            }

            if let Some(filters_override) = req.webhook_filters {
                match &mut next_schedule {
                    StoredSchedule::Webhook { filters, .. } => {
                        *filters = match filters_override {
                            None => None,
                            Some(list) if list.is_empty() => None,
                            Some(list) => Some(list),
                        };
                    }
                    _ => {
                        return Err(ScheduleError::InvalidRequest(
                            "webhook filters can only be updated on a webhook scheduled task"
                                .to_owned(),
                        ));
                    }
                }
            }

            let is_webhook = next_schedule.is_webhook();
            let (next_webhook_token, next_webhook_secret_digest, mut next_webhook_secret_ref) =
                if !is_webhook {
                    (None, None, None)
                } else {
                    // Moving from non-webhook -> webhook rotates/generates a fresh opaque token.
                    let token = if was_webhook {
                        existing
                            .webhook_token
                            .clone()
                            .unwrap_or_else(crate::util::new_token)
                    } else {
                        crate::util::new_token()
                    };

                    let digest = match &req.webhook_secret {
                        None => {
                            if was_webhook {
                                existing.webhook_secret_digest.clone()
                            } else {
                                None
                            }
                        }
                        Some(None) => None,
                        Some(Some(raw)) if raw.is_empty() => None,
                        Some(Some(raw)) => Some(digest_webhook_secret(raw)),
                    };

                    let secret_ref = match &req.webhook_signature_secret_ref {
                        None => {
                            if was_webhook {
                                existing.webhook_signature_secret_ref.clone()
                            } else {
                                None
                            }
                        }
                        Some(None) => None,
                        Some(Some(raw)) => {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_owned())
                            }
                        }
                    };

                    (Some(token), digest, secret_ref)
                };

            if let Some(sig) = next_schedule.webhook_signature_mut() {
                if req.webhook_signature_secret_ref.is_some() {
                    sig.secret_ref = next_webhook_secret_ref.clone();
                } else if let Some(sig_ref) = sig
                    .secret_ref
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    next_webhook_secret_ref = Some(sig_ref.to_owned());
                    sig.secret_ref = next_webhook_secret_ref.clone();
                } else {
                    sig.secret_ref = next_webhook_secret_ref.clone();
                }

                if next_webhook_secret_digest.is_some() || next_webhook_secret_ref.is_some() {
                    sig.secret_set = true;
                } else if matches!(req.webhook_secret, Some(None))
                    || matches!(req.webhook_signature_secret_ref, Some(None))
                {
                    sig.secret_set = false;
                }
            }

            let schedule_changed = schedule_replaced && next_schedule != existing.schedule;
            let next_run_at_ms = if !next_enabled || is_webhook {
                None
            } else if !existing.enabled || schedule_changed || existing.next_run_at_ms.is_none() {
                compute_next_run_ms(&next_schedule, now_ms)
            } else {
                existing.next_run_at_ms
            };

            let next_creator_runtime_mode = req
                .creator_runtime_mode
                .or_else(|| existing.creator_runtime_mode.clone());
            let updated = TaskRecord {
                title: next_title,
                prompt: next_prompt,
                enabled: next_enabled,
                bound_thread_id: next_bound_thread_id,
                fresh_session: next_fresh_session,
                schedule: next_schedule,
                notification_policy: next_policy,
                next_run_at_ms,
                webhook_token: next_webhook_token,
                webhook_secret_digest: next_webhook_secret_digest,
                webhook_signature_secret_ref: next_webhook_secret_ref,
                creator_runtime_mode: next_creator_runtime_mode,
                updated_at_ms: now_ms,
                ..existing
            };
            store.update_task(&updated)?;
            updated
        };

        self.poke();
        Ok(updated.to_view())
    }

    /// Delete a scheduled task by ID, enforcing `caller_project_id` match when provided.
    /// Returns `Ok(true)` if deleted, `Ok(false)` if not found.
    pub fn delete_task(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<bool, ScheduleError> {
        let deleted = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let Some(existing) = store.get_task(id)? else {
                return Ok(false);
            };
            if let Some(caller_pid) = caller_project_id
                && existing.project_id != caller_pid
            {
                return Err(ScheduleError::PermissionDenied(format!(
                    "scheduled task '{id}' belongs to a different project"
                )));
            }
            store.delete_task(id)?
        };
        if deleted {
            self.poke();
        }
        Ok(deleted)
    }

    /// List recorded webhook deliveries for a task (newest first).
    pub fn list_deliveries(
        &self,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<Vec<WebhookDeliveryView>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        let existing = store.get_task(task_id)?.ok_or_else(|| {
            ScheduleError::NotFound(format!("scheduled task '{task_id}' not found"))
        })?;
        if let Some(caller_pid) = caller_project_id
            && existing.project_id != caller_pid
        {
            return Err(ScheduleError::PermissionDenied(format!(
                "scheduled task '{task_id}' belongs to a different project"
            )));
        }
        let rows = store.list_deliveries(task_id, DEFAULT_DELIVERIES_LIMIT)?;
        Ok(rows.iter().map(WebhookDeliveryRecord::to_view).collect())
    }

    /// Record a webhook delivery for a task (used by tests and future webhook ingress).
    pub fn record_delivery(
        &self,
        delivery: NewWebhookDelivery,
    ) -> Result<WebhookDeliveryView, ScheduleError> {
        let received_at_ms = delivery.received_at_ms.unwrap_or_else(|| self.now_ms());
        let record = WebhookDeliveryRecord {
            id: delivery.id.unwrap_or_else(|| crate::util::new_id("whdel")),
            task_id: delivery.task_id,
            received_at_ms,
            method: delivery.method,
            content_type: delivery.content_type,
            body_bytes: delivery.body_bytes,
            outcome: delivery.outcome,
            signature_verified: delivery.signature_verified,
            pending_window: delivery.pending_window,
            firing_accepted: delivery.firing_accepted,
            missing_fields: delivery.missing_fields,
            error: delivery.error,
        };
        let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        if store.get_task(&record.task_id)?.is_none() {
            return Err(ScheduleError::NotFound(format!(
                "scheduled task '{}' not found",
                record.task_id
            )));
        }
        store.insert_delivery(&record)?;
        Ok(record.to_view())
    }

    /// Trigger a non-webhook scheduled task immediately without waiting for the agent turn to finish.
    pub async fn run_now(
        &self,
        host: &Host,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<RunNowOutcome, ScheduleError> {
        let task = {
            let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let task = store.get_task(task_id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{task_id}' not found"))
            })?;
            if let Some(caller_pid) = caller_project_id
                && task.project_id != caller_pid
            {
                return Err(ScheduleError::PermissionDenied(format!(
                    "scheduled task '{task_id}' belongs to a different project"
                )));
            }
            if task.schedule.is_webhook() {
                return Err(ScheduleError::InvalidRequest(
                    "webhook-triggered scheduled tasks cannot be run manually".to_owned(),
                ));
            }
            task
        };

        self.dispatch_task(host, task, self.now_ms()).await
    }

    /// Spawn the background ticker loop tracked by `host.track(...)`.
    pub fn start_background(self: &Arc<Self>, host: &Host) {
        let service = Arc::clone(self);
        let host_clone = host.clone();
        let handle = tokio::spawn(async move {
            service.ticker_loop(host_clone).await;
        });
        host.track(&handle);
    }

    async fn ticker_loop(self: Arc<Self>, host: Host) {
        let mut last_maintenance_ms = self.now_ms();
        loop {
            if host.is_shutting_down() {
                let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                store.maintain(true);
                return;
            }

            // Register wakeup interest BEFORE querying the store so a concurrent create/update/poke
            // cannot slip between the query and sleeping.
            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let now_ms = self.now_ms();
            if now_ms.saturating_sub(last_maintenance_ms) >= STORE_MAINTENANCE_INTERVAL_MS {
                let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                store.maintain(true);
                last_maintenance_ms = now_ms;
            }

            let earliest = {
                let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                match store.earliest_next_run_ms() {
                    Ok(v) => v,
                    Err(err) => {
                        tracing::warn!(%err, "scheduled tasks ticker failed to query earliest next_run_at_ms");
                        None
                    }
                }
            };

            let now_ms = self.now_ms();
            if let Some(next_ms) = earliest
                && next_ms <= now_ms
            {
                let claimed = {
                    let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                    match store.claim_due_tasks(now_ms) {
                        Ok(tasks) => tasks,
                        Err(err) => {
                            tracing::warn!(%err, "scheduled tasks ticker failed to claim due tasks");
                            Vec::new()
                        }
                    }
                };

                for task in claimed {
                    if host.is_shutting_down() {
                        return;
                    }
                    let svc = Arc::clone(&self);
                    let dispatch_host = host.clone();
                    let dispatch_handle = tokio::spawn(async move {
                        if let Err(err) = svc.dispatch_task(&dispatch_host, task, now_ms).await {
                            tracing::warn!(%err, "scheduled task dispatch failed");
                        }
                    });
                    host.track(&dispatch_handle);
                }
                continue;
            }

            let sleep_dur = match earliest {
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

    /// Dispatch a single scheduled task firing into its bound thread or a fresh top-level thread.
    /// Returns immediately once the input is admitted to the thread actor (never blocks on turn completion).
    pub(crate) async fn dispatch_task(
        &self,
        host: &Host,
        task: TaskRecord,
        now_ms: i64,
    ) -> Result<RunNowOutcome, ScheduleError> {
        if host.is_shutting_down() {
            return Err(ScheduleError::Internal("host is shutting down".to_owned()));
        }

        let _guard = DispatchGuard::acquire(&self.dispatching, &task.id).ok_or_else(|| {
            ScheduleError::Conflict(format!(
                "scheduled task '{}' is already dispatching",
                task.id
            ))
        })?;

        let firing_id = crate::util::new_id("fire");
        let started_at = format_rfc3339_ms(now_ms);

        // Resolve target thread (either existing bound thread or create a new top-level User thread).
        let (target_tid, bound_thread_id_update) = match &task.bound_thread_id {
            Some(bound_id) => {
                let tid = ThreadId::new(bound_id.clone());
                if host.inner.store.card(&tid).is_none() {
                    let err_msg = "bound thread not found";
                    let failed_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: Some(bound_id.clone()),
                        status: "failed".to_owned(),
                        dispatch_status: "failed".to_owned(),
                        started_at,
                        finished_at: Some(format_rfc3339_ms(self.now_ms())),
                        error: Some(err_msg.to_owned()),
                    };
                    let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                    let _ = store.record_dispatch_failed(&task.id, now_ms, failed_run, err_msg);
                    return Err(ScheduleError::NotFound(format!(
                        "bound thread '{}' not found",
                        bound_id
                    )));
                }
                (tid, None)
            }
            None => {
                let (cwd, selection, runtime_mode, project_id) =
                    resolve_new_thread_defaults(host, &task);
                let title = clamp_chars(&task.title, CARD_TITLE_MAX_CHARS);
                let card = create_thread(
                    host,
                    None,
                    NewThread {
                        kind: ThreadKind::User,
                        title,
                        bot_id: None,
                        parent: None,
                        launched_by: None,
                        side_chat_of: None,
                        engine: engine_config(&selection, runtime_mode, cwd),
                        project_id,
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
                        started_at: started_at.clone(),
                        finished_at: Some(format_rfc3339_ms(self.now_ms())),
                        error: Some(err_msg.clone()),
                    };
                    let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                    let _ = store.record_dispatch_failed(&task.id, now_ms, failed_run, &err_msg);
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

        // Subscribe to thread events and card updates BEFORE sending Msg::Input so we cannot
        // miss a fast completion.
        let card_rx = host.inner.cards_tx.subscribe();
        let (live_rx, _) = host.watch(&target_tid);

        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: task.prompt.clone(),
            attachments: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: firing_id.clone(),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
        };

        let (tx, rx) = oneshot::channel();
        if !host.send(&target_tid, Msg::Input(input, tx)) {
            let err_msg = format!("thread '{}' actor unavailable", target_tid);
            let failed_run = LastRunRecord {
                firing_id: firing_id.clone(),
                run_id: None,
                thread_id: Some(target_tid.as_str().to_owned()),
                status: "failed".to_owned(),
                dispatch_status: "failed".to_owned(),
                started_at,
                finished_at: Some(format_rfc3339_ms(self.now_ms())),
                error: Some(err_msg.clone()),
            };
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let _ = store.record_dispatch_failed(&task.id, now_ms, failed_run, &err_msg);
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
                    started_at,
                    finished_at: Some(format_rfc3339_ms(self.now_ms())),
                    error: Some(err_msg.clone()),
                };
                let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                let _ = store.record_dispatch_failed(&task.id, now_ms, failed_run, &err_msg);
                return Err(ScheduleError::Internal(err_msg));
            }
            Err(_) => {
                let err_msg = "thread actor stopped before admitting scheduled input".to_owned();
                let failed_run = LastRunRecord {
                    firing_id: firing_id.clone(),
                    run_id: None,
                    thread_id: Some(target_tid.as_str().to_owned()),
                    status: "failed".to_owned(),
                    dispatch_status: "failed".to_owned(),
                    started_at,
                    finished_at: Some(format_rfc3339_ms(self.now_ms())),
                    error: Some(err_msg.clone()),
                };
                let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                let _ = store.record_dispatch_failed(&task.id, now_ms, failed_run, &err_msg);
                return Err(ScheduleError::Internal(err_msg));
            }
        };

        let run_id_str = ack.run_id.as_ref().map(|r| r.as_str().to_owned());
        let last_run = LastRunRecord {
            firing_id: firing_id.clone(),
            run_id: run_id_str.clone(),
            thread_id: Some(target_tid.as_str().to_owned()),
            status: "running".to_owned(),
            dispatch_status: "accepted".to_owned(),
            started_at,
            finished_at: None,
            error: None,
        };

        let updated_task = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            store.record_dispatch_started(&task.id, now_ms, bound_thread_id_update, last_run)?
        };

        // Spawn lightweight completion watcher tracked by Host so shutdown aborts it cleanly.
        self.spawn_run_watcher(
            host,
            task.id.clone(),
            firing_id.clone(),
            target_tid.clone(),
            ack.input_id,
            ack.run_id,
            live_rx,
            card_rx,
        );

        let view = updated_task
            .map(|t| t.to_view())
            .unwrap_or_else(|| task.to_view());

        let link = host
            .inner
            .store
            .card(&target_tid)
            .map(|card| format!("[{}](goat-thread://v1/{})", card.title, card.id));

        Ok(RunNowOutcome {
            scheduled_task_id: task.id,
            firing_id,
            thread_id: target_tid.as_str().to_owned(),
            link,
            run_id: run_id_str,
            dispatch_status: "accepted".to_owned(),
            task: view,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_run_watcher(
        &self,
        host: &Host,
        task_id: String,
        firing_id: String,
        thread_id: ThreadId,
        input_id: InputId,
        initial_run_id: Option<RunId>,
        mut live_rx: broadcast::Receiver<ThreadLive>,
        mut card_rx: broadcast::Receiver<CardUpdate>,
    ) {
        let store = Arc::clone(&self.store);
        let clock = Arc::clone(&self.clock);
        let watch_host = host.clone();
        let handle = tokio::spawn(async move {
            let mut tracked_run_id = initial_run_id;
            let mut seen_started = tracked_run_id.is_some();

            // Check immediately in case the run already settled before this task was polled.
            if let Some((succeeded, error)) =
                check_already_settled(&watch_host, &thread_id, &input_id, tracked_run_id.as_ref())
            {
                finish_watched_run(
                    &store,
                    &clock,
                    &task_id,
                    &firing_id,
                    tracked_run_id.as_ref().map(RunId::as_str),
                    succeeded,
                    error,
                );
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
                                        tracked_run_id = Some(rs.run_id.clone());
                                        seen_started = true;
                                    }
                                    LogEvent::InputDelivered(delivered)
                                        if delivered.input_id == input_id =>
                                    {
                                        if tracked_run_id.is_none() {
                                            tracked_run_id = Some(delivered.run_id.clone());
                                            seen_started = true;
                                        }
                                        if delivered.outcome == DeliveryOutcome::Refused {
                                            finish_watched_run(
                                                &store,
                                                &clock,
                                                &task_id,
                                                &firing_id,
                                                tracked_run_id.as_ref().map(RunId::as_str),
                                                false,
                                                Some(
                                                    "scheduled input delivery was refused"
                                                        .to_owned(),
                                                ),
                                            );
                                            return;
                                        }
                                    }
                                    LogEvent::InputChanged(changed)
                                        if changed.input_id == input_id
                                            && changed.cancelled == Some(true) =>
                                    {
                                        finish_watched_run(
                                            &store,
                                            &clock,
                                            &task_id,
                                            &firing_id,
                                            tracked_run_id.as_ref().map(RunId::as_str),
                                            false,
                                            Some("scheduled input was cancelled".to_owned()),
                                        );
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
                                            &store,
                                            &clock,
                                            &task_id,
                                            &firing_id,
                                            Some(finished.run_id.as_str()),
                                            succeeded,
                                            error,
                                        );
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            Ok(_) => {}
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                if let Some((succeeded, error)) = check_already_settled(
                                    &watch_host,
                                    &thread_id,
                                    &input_id,
                                    tracked_run_id.as_ref(),
                                ) {
                                    finish_watched_run(
                                        &store,
                                        &clock,
                                        &task_id,
                                        &firing_id,
                                        tracked_run_id.as_ref().map(RunId::as_str),
                                        succeeded,
                                        error,
                                    );
                                    return;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                // Thread live channel closed; fall back to card/store inspection.
                                if let Some((succeeded, error)) = check_already_settled(
                                    &watch_host,
                                    &thread_id,
                                    &input_id,
                                    tracked_run_id.as_ref(),
                                ) {
                                    finish_watched_run(
                                        &store,
                                        &clock,
                                        &task_id,
                                        &firing_id,
                                        tracked_run_id.as_ref().map(RunId::as_str),
                                        succeeded,
                                        error,
                                    );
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
                                    &store,
                                    &clock,
                                    &task_id,
                                    &firing_id,
                                    tracked_run_id.as_ref().map(RunId::as_str),
                                    false,
                                    Some("target thread was deleted".to_owned()),
                                );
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
                                        &store,
                                        &clock,
                                        &task_id,
                                        &firing_id,
                                        tracked_run_id.as_ref().map(RunId::as_str),
                                        succeeded,
                                        error,
                                    );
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

fn finish_watched_run(
    store: &Arc<Mutex<ScheduleStore>>,
    clock: &ScheduleClock,
    task_id: &str,
    firing_id: &str,
    run_id: Option<&str>,
    succeeded: bool,
    error: Option<String>,
) {
    let finished_at_ms = (clock)();
    let mut guard = store.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(err) =
        guard.record_run_finished(task_id, firing_id, run_id, succeeded, finished_at_ms, error)
    {
        tracing::warn!(task_id, firing_id, %err, "failed to record scheduled task run completion");
    }
}

/// Check if the dispatched input/run has already finished according to the store's card and fold.
fn check_already_settled(
    host: &Host,
    thread_id: &ThreadId,
    input_id: &InputId,
    tracked_run_id: Option<&RunId>,
) -> Option<(bool, Option<String>)> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Some((false, Some("target thread was deleted".to_owned())));
    };
    let fold = host.inner.store.fold(thread_id)?;

    let still_queued = fold.queued_inputs.iter().any(|q| &q.input_id == input_id)
        || fold.steered_inputs.iter().any(|q| &q.input_id == input_id)
        || fold.pending_steers.iter().any(|q| &q.input_id == input_id);
    if still_queued {
        return None;
    }

    if let Some(run_id) = tracked_run_id {
        if fold.active_run_id.as_ref() == Some(run_id) {
            return None;
        }
    } else if fold.active_run_input_ids.contains(input_id) || fold.active_run_id.is_some() {
        return None;
    }

    // Input is neither queued nor part of an active run, and a finished outcome is on the card.
    if card.latest_run_outcome.is_some() {
        Some(outcome_from_card(&card))
    } else {
        None
    }
}

fn outcome_from_card(card: &goat2_contracts::ThreadCard) -> (bool, Option<String>) {
    match card.latest_run_outcome.as_ref() {
        Some(LatestRunOutcome::Completed) => (true, None),
        Some(other) => (
            false,
            Some(format!("run ended with outcome {}", other.as_str())),
        ),
        None => match card.status {
            ThreadStatus::Failed => (false, Some("thread ended in failed status".to_owned())),
            _ => (true, None),
        },
    }
}

fn resolve_new_thread_defaults(
    host: &Host,
    task: &TaskRecord,
) -> (
    String,
    ModelSelection,
    goat2_contracts::RuntimeMode,
    Option<ProjectId>,
) {
    let project_id_opt = if !task.project_id.trim().is_empty() && task.project_id != "default" {
        Some(ProjectId::new(task.project_id.clone()))
    } else {
        None
    };

    let project = project_id_opt.as_ref().and_then(|pid| {
        host.inner
            .projects
            .as_ref()
            .ok()
            .and_then(|projects| projects.get(pid, false))
    });

    let cwd = task
        .creator_cwd
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            project
                .as_ref()
                .map(|p| p.workspace_root.as_str().to_owned())
        })
        .unwrap_or_else(|| host.inner.opts.default_cwd.clone());

    let model_selection = task
        .creator_model_selection
        .clone()
        .or_else(|| project.and_then(|p| p.default_model_selection))
        .unwrap_or_else(|| ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: DEFAULT_CODEX_MODEL.to_owned(),
            options: None,
        });

    let runtime_mode = task
        .creator_runtime_mode
        .clone()
        .unwrap_or(DEFAULT_RUNTIME_MODE);

    (cwd, model_selection, runtime_mode, project_id_opt)
}

/// RAII guard preventing concurrent dispatches of the same scheduled task ID.
struct DispatchGuard {
    set: Arc<Mutex<HashSet<String>>>,
    task_id: String,
}

impl DispatchGuard {
    fn acquire(set: &Arc<Mutex<HashSet<String>>>, task_id: &str) -> Option<Self> {
        let mut guard = set.lock().unwrap_or_else(|p| p.into_inner());
        if guard.insert(task_id.to_owned()) {
            Some(Self {
                set: Arc::clone(set),
                task_id: task_id.to_owned(),
            })
        } else {
            None
        }
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        let mut guard = self.set.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(&self.task_id);
    }
}
