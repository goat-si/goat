//! Background ticker loop, CRUD service API, and non-blocking Host dispatch runner
//! for scheduled tasks.

mod dispatch;
mod watch;
mod webhook;

use std::collections::{HashMap, HashSet};
use std::path::Path;
#[cfg(test)]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::limits::CARD_TITLE_MAX_CHARS;
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    BotRole, DeliveryOutcome, InputId, InputMode, InputSource, LogEvent, ModelSelection,
    NotificationSource, NotifyKind, ProjectId, RunId, RunOutcome, ThreadId, ThreadKind,
    ThreadStatus, UserNotified,
};
use tokio::sync::{Notify, broadcast, oneshot};

use crate::api::{CardUpdate, ThreadLive};
use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput};
use crate::core::commands::{DEFAULT_RUNTIME_MODE, NewThread, create_thread, engine_config};

use super::quiet::{self, should_notify_for_run};
use super::store::ScheduleStore;
use super::time::format_rfc3339_ms;
use super::{
    CreateTaskRequest, DEFAULT_DELIVERIES_LIMIT, LastRunRecord, NewWebhookDelivery, RunNowOutcome,
    RunSettlement, ScheduleClock, ScheduleError, StoredSchedule, StoredTiming, TaskRecord,
    TaskView, UpdateTaskRequest, WebhookDeliveryRecord, WebhookDeliveryView, compute_next_run_for,
    system_clock,
};

// Request validation, the guards and the log reads live in goat2-host-ports (Wave F).
use goat2_host_ports::scheduled_tasks::edit::{new_task_record, updated_task_record};
use goat2_host_ports::scheduled_tasks::guards::{
    ActiveRunGuard, ActiveScheduledRun, MAX_TICK_SLEEP, RunningGuard, add_wake, next_tick_backoff,
};
pub(crate) use goat2_host_ports::scheduled_tasks::guards::{DispatchGuard, ScheduleWakes};
pub(crate) use goat2_host_ports::scheduled_tasks::run_log::run_reply_and_notified;
use goat2_host_ports::scheduled_tasks::run_log::{
    WatchedFiring, active_run_matches, check_already_settled, outcome_from_card, scheduled_ancestry,
};

/// Interval between periodic non-blocking SQLite vacuum + WAL checkpoint passes.
const STORE_MAINTENANCE_INTERVAL_MS: i64 = 5 * 60 * 1000;

#[cfg(test)]
mod test_hooks {
    use super::*;

    impl ScheduledTaskService {
        /// The ticker's dispatch of a task it claimed earlier (`claimed` is that claim's
        /// record): the dispatch guard is taken only now, after the claim.
        pub(crate) async fn dispatch_claimed_for_test(
            &self,
            host: &Host,
            claimed: TaskRecord,
        ) -> Result<RunNowOutcome, ScheduleError> {
            let guard = DispatchGuard::acquire(&self.dispatching, &self.dispatch_done, &claimed.id)
                .expect("no other dispatch of this task");
            self.dispatch_task_with_guard(host, claimed, self.now_ms(), None, guard, true)
                .await
        }

        pub(crate) fn task_record_for_test(&self, id: &str) -> TaskRecord {
            let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            store.get_task(id).unwrap().unwrap()
        }
    }
}

/// Host-owned scheduled task registry, persistence facade, and background runner.
pub struct ScheduledTaskService {
    store: Arc<Mutex<ScheduleStore>>,
    clock: ScheduleClock,
    wake: Arc<Notify>,
    dispatching: Arc<Mutex<HashSet<String>>>,
    dispatch_done: Arc<Notify>,
    running: Arc<AtomicBool>,
    active_runs: Arc<Mutex<HashMap<String, ActiveScheduledRun>>>,
    scheduled_descendants: Arc<Mutex<HashSet<ThreadId>>>,
    #[cfg(test)]
    tick_claim_attempts: Arc<AtomicU64>,
}

impl ScheduledTaskService {
    /// Whether one of the captured system inputs belongs to an active webhook firing.
    pub(crate) fn memory_is_webhook_input(&self, thread: &ThreadId, inputs: &[InputId]) -> bool {
        self.active_runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .any(|run| {
                run.webhook
                    && &run.thread_id == thread
                    && run.input_id.as_ref().is_some_and(|id| inputs.contains(id))
            })
    }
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
            dispatch_done: Arc::new(Notify::new()),
            running: Arc::new(AtomicBool::new(false)),
            active_runs: Arc::new(Mutex::new(HashMap::new())),
            scheduled_descendants: Arc::new(Mutex::new(HashSet::new())),
            #[cfg(test)]
            tick_claim_attempts: Arc::new(AtomicU64::new(0)),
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
            dispatch_done: Arc::new(Notify::new()),
            running: Arc::new(AtomicBool::new(false)),
            active_runs: Arc::new(Mutex::new(HashMap::new())),
            scheduled_descendants: Arc::new(Mutex::new(HashSet::new())),
            #[cfg(test)]
            tick_claim_attempts: Arc::new(AtomicU64::new(0)),
        }))
    }

    /// Whether the background ticker loop is currently running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Wake any waiters (ticker loop or serialized `run_now` callers) when the host shuts down.
    pub(crate) fn notify_shutdown(&self) {
        self.dispatch_done.notify_waiters();
        self.wake.notify_waiters();
    }

    #[cfg(test)]
    pub(crate) fn acquire_dispatch_guard_for_test(&self, task_id: &str) -> DispatchGuard {
        DispatchGuard::acquire(&self.dispatching, &self.dispatch_done, task_id)
            .expect("dispatch guard should be available in test")
    }

    #[cfg(test)]
    pub(crate) fn tick_claim_attempts_for_test(&self) -> u64 {
        self.tick_claim_attempts.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn reset_tick_claim_attempts_for_test(&self) {
        self.tick_claim_attempts.store(0, Ordering::SeqCst);
    }

    /// Mark a child or launched thread spawned during a scheduled task run so it cannot bypass
    /// the recursive scheduling hard-block.
    pub(crate) fn mark_scheduled_descendant(&self, thread_id: ThreadId) {
        let mut guard = self
            .scheduled_descendants
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.insert(thread_id);
    }

    /// Returns `Ok(true)` if `(thread_id, run_id)` is executing a scheduled task firing OR was
    /// spawned/launched by a scheduled task run (including transitive descendants).
    /// Returns `Err(())` if thread logs cannot be read so callers fail closed.
    pub async fn is_scheduled_task_origin(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<bool, ()> {
        // Fast path 1: descendant threads explicitly marked when spawned from a scheduled run.
        {
            let descendants = self
                .scheduled_descendants
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if descendants.contains(thread_id) {
                return Ok(true);
            }
        }

        // Fast path 2: active in-memory scheduled firings (covers both fresh-thread and
        // bound-thread runs, including the window right before `RunStarted` reaches the watcher).
        let active_snapshot: Vec<ActiveScheduledRun> = {
            let active = self.active_runs.lock().unwrap_or_else(|p| p.into_inner());
            active.values().cloned().collect()
        };
        if active_run_matches(
            host.inner.store.as_ref(),
            &active_snapshot,
            thread_id,
            Some(run_id),
        ) {
            return Ok(true);
        }

        // Durable check: inspect the thread log and walk `parent` / `launched_by` ancestry
        // (fail-closed on any log read error).
        let store = host.inner.store.clone();
        let descendants_snapshot: HashSet<ThreadId> = {
            let descendants = self
                .scheduled_descendants
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            descendants.clone()
        };
        let start_tid = thread_id.clone();
        let start_rid = run_id.clone();
        tokio::task::spawn_blocking(move || {
            scheduled_ancestry(
                &store,
                &descendants_snapshot,
                &active_snapshot,
                start_tid,
                start_rid,
            )
        })
        .await
        .map_err(|_| ())?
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
        let record = new_task_record(req, || self.now_ms())?;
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

            let updated = updated_task_record(existing, req, now_ms)?;
            store.update_task(&updated)?;
            updated
        };

        self.poke();
        Ok(updated.to_view())
    }

    /// Set a task's top-of-hour stagger opt-out (`exactTiming`) and `activeHours` window, and
    /// recompute its next automatic firing under the new rules.
    pub fn set_task_timing(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
        timing: StoredTiming,
    ) -> Result<TaskView, ScheduleError> {
        let timing = timing.validate_and_normalize()?;
        let now_ms = self.now_ms();
        let updated = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let mut task = store.get_task(id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{id}' not found"))
            })?;
            if let Some(caller_pid) = caller_project_id
                && task.project_id != caller_pid
            {
                return Err(ScheduleError::PermissionDenied(format!(
                    "scheduled task '{id}' belongs to a different project"
                )));
            }
            task.timing = timing;
            if task.enabled && !task.schedule.is_webhook() {
                task.next_run_at_ms =
                    compute_next_run_for(&task.id, &task.schedule, &task.timing, now_ms);
            }
            task.updated_at_ms = now_ms;
            store.update_task(&task)?;
            task
        };
        self.poke();
        Ok(updated.to_view())
    }

    /// One ticker pass at `now_ms` for deterministic tests: claim due tasks and dispatch each,
    /// awaiting admission. Returns how many firings were dispatched.
    #[cfg(test)]
    pub(crate) async fn fire_due_for_test(&self, host: &Host, now_ms: i64) -> usize {
        let claimed = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            store.claim_due_tasks(now_ms).expect("claim due tasks")
        };
        let count = claimed.len();
        for task in claimed {
            let _ = self.dispatch_task(host, task, now_ms).await;
        }
        count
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

    /// [Self::delete_task] that also returns the stored, unfinished firings of the deleted task
    /// (its records go with it); the caller hands them to [Self::purge_wakes] after letting go of
    /// any thread fence it holds.
    pub(crate) fn delete_task_with_wakes(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<Option<ScheduleWakes>, ScheduleError> {
        let task = self
            .store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_task(id)?;
        if !self.delete_task(id, caller_project_id)? {
            return Ok(None);
        }
        let open = task
            .iter()
            .flat_map(|t| t.recent_runs.iter().chain(&t.last_run));
        let mut wakes = ScheduleWakes::new();
        for run in open.filter(|run| run.completed_at.is_none()) {
            if let Some(thread) = &run.thread_id {
                add_wake(&mut wakes, ThreadId::new(thread.clone()), &run.firing_id);
            }
        }
        Ok(Some(wakes))
    }

    /// Cancels the deleted task's firings still waiting in a thread's queue, so a deleted schedule
    /// leaves no ghost wake. A dispatch that claimed the task before the delete finishes first, so
    /// its firing is among the live ones read here; no new dispatch starts for a deleted task.
    pub(crate) async fn purge_wakes(&self, host: &Host, task_id: &str, mut wakes: ScheduleWakes) {
        loop {
            let notified = self.dispatch_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if DispatchGuard::acquire(&self.dispatching, &self.dispatch_done, task_id).is_some()
                || host.is_shutting_down()
            {
                break;
            }
            notified.await;
        }
        for (firing, run) in self
            .active_runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
        {
            if run.task_id == task_id {
                add_wake(&mut wakes, run.thread_id.clone(), firing);
            }
        }
        for (thread, ids) in wakes {
            let cancelled =
                crate::core::commands::ask(host, &thread, |tx| Msg::CancelWatchWakes(ids, tx));
            if let Err(error) = cancelled.await
                && error.code != crate::api::Reason::ThreadNotFound
            {
                tracing::warn!(thread = %thread, task = task_id, reason = %error.message, "a deleted schedule's queued wake was not cancelled");
            }
        }
    }

    /// Pause all currently enabled scheduled tasks bound to `thread_id`.
    /// Returns the IDs of tasks transitioned from enabled to disabled so a later restore
    /// re-enables only those tasks (leaving manually disabled tasks off).
    pub fn pause_tasks_for_thread(&self, thread_id: &str) -> Result<Vec<String>, ScheduleError> {
        let now_ms = self.now_ms();
        let paused = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let tasks = store.list_tasks_by_bound_thread(thread_id)?;
            let mut paused = Vec::new();
            for mut task in tasks {
                if !task.enabled {
                    continue;
                }
                task.enabled = false;
                task.next_run_at_ms = None;
                task.updated_at_ms = now_ms;
                store.update_task(&task)?;
                paused.push(task.id);
            }
            paused
        };
        if !paused.is_empty() {
            self.poke();
        }
        Ok(paused)
    }

    /// Re-enable previously paused scheduled tasks by ID when they still exist and remain bound
    /// to `expected_thread_id`. Tasks deleted or rebound in the meantime are skipped cleanly.
    pub fn resume_tasks_by_ids(
        &self,
        task_ids: &[String],
        expected_thread_id: &str,
    ) -> Result<Vec<String>, ScheduleError> {
        let now_ms = self.now_ms();
        let resumed = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let mut resumed = Vec::new();
            for id in task_ids {
                let Some(mut task) = store.get_task(id)? else {
                    continue;
                };
                if task.bound_thread_id.as_deref() != Some(expected_thread_id) {
                    continue;
                }
                if task.enabled {
                    continue;
                }
                task.enabled = true;
                task.next_run_at_ms = if task.schedule.is_webhook() {
                    None
                } else {
                    compute_next_run_for(&task.id, &task.schedule, &task.timing, now_ms)
                };
                task.updated_at_ms = now_ms;
                store.update_task(&task)?;
                resumed.push(task.id);
            }
            resumed
        };
        if !resumed.is_empty() {
            self.poke();
        }
        Ok(resumed)
    }

    /// Permanently delete all scheduled tasks bound to `thread_id`.
    pub fn delete_tasks_for_thread(&self, thread_id: &str) -> Result<usize, ScheduleError> {
        let deleted = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            store.delete_tasks_by_bound_thread(thread_id)?
        };
        if deleted > 0 {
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
    ///
    /// When the task targets a bound thread that already has a dispatched but unstarted firing for
    /// this same task and prompt queued behind a busy turn, coalesces into that pending firing and
    /// returns its existing `firing_id` instead of queueing duplicate prompts.
    pub async fn run_now(
        &self,
        host: &Host,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<RunNowOutcome, ScheduleError> {
        // Validate upfront so missing, unauthorized, or webhook tasks fail fast without waiting.
        self.load_manual_task(task_id, caller_project_id)?;

        loop {
            // Register wakeup interest BEFORE checking `is_shutting_down()` or trying to acquire
            // `DispatchGuard` so neither host shutdown nor a concurrent guard drop can slip
            // between the check and awaiting.
            let notified = self.dispatch_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if host.is_shutting_down() {
                return Err(ScheduleError::Internal("host is shutting down".to_owned()));
            }

            let Some(guard) =
                DispatchGuard::acquire(&self.dispatching, &self.dispatch_done, task_id)
            else {
                notified.await;
                continue;
            };

            let task = self.load_manual_task(task_id, caller_project_id)?;
            if let Some(coalesced) = self.find_pending_bound_firing(host, &task) {
                return Ok(coalesced);
            }

            return self
                .dispatch_task_with_guard(host, task, self.now_ms(), None, guard, false)
                .await;
        }
    }

    fn load_manual_task(
        &self,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<TaskRecord, ScheduleError> {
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
        Ok(task)
    }

    /// Return the existing firing if `task` already has a dispatched, unstarted firing for the
    /// same bound thread and prompt sitting in the thread's input queue.
    fn find_pending_bound_firing(&self, host: &Host, task: &TaskRecord) -> Option<RunNowOutcome> {
        let bound_id = task.bound_thread_id.as_deref()?;
        let bound_tid = ThreadId::new(bound_id.to_owned());
        let card = host.inner.store.card(&bound_tid)?;
        if crate::bot::registry::bot_of_thread(host, &bound_tid)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return None;
        }
        let fold = host.inner.store.fold(&bound_tid)?;

        let existing_firing_id = {
            let active = self.active_runs.lock().unwrap_or_else(|p| p.into_inner());
            fold.queued_inputs.iter().find_map(|queued| {
                if queued.text != task.prompt
                    || fold.active_run_input_ids.contains(&queued.input_id)
                {
                    return None;
                }
                active.iter().find_map(|(firing_id, entry)| {
                    (entry.task_id == task.id
                        && entry.thread_id == bound_tid
                        && entry.run_id.is_none()
                        && entry.input_id.as_ref() == Some(&queued.input_id))
                    .then(|| firing_id.clone())
                })
            })
        }?;

        let link = Some(format!("[{}](goat-thread://v1/{})", card.title, card.id));
        Some(RunNowOutcome {
            scheduled_task_id: task.id.clone(),
            firing_id: existing_firing_id,
            thread_id: bound_id.to_owned(),
            link,
            run_id: None,
            dispatch_status: "accepted".to_owned(),
            task: task.to_view(),
        })
    }

    /// Spawn the background ticker loop tracked by `host.track(...)`.
    pub fn start_background(self: &Arc<Self>, host: &Host) {
        if host.is_shutting_down() {
            return;
        }
        self.running.store(true, Ordering::SeqCst);
        let running_guard = RunningGuard(Arc::clone(&self.running));
        let service = Arc::clone(self);
        let host_clone = host.clone();
        let handle = tokio::spawn(async move {
            let _running_guard = running_guard;
            service.ticker_loop(host_clone).await;
        });
        host.track(&handle);
    }
}
#[cfg(test)]
mod memory_origin_tests {
    use super::*;

    #[test]
    fn memory_webhook_origin_matches_only_the_firing_input() {
        let service = ScheduledTaskService::in_memory(None).unwrap();
        let thread = ThreadId::new("thread");
        let guard = ActiveRunGuard::register(
            &service.active_runs,
            "task".into(),
            "firing".into(),
            thread.clone(),
            false,
            true,
        );
        guard.set_input_and_run(&InputId::new("webhook"), None);
        assert!(service.memory_is_webhook_input(&thread, &[InputId::new("webhook")]));
        assert!(!service.memory_is_webhook_input(&thread, &[InputId::new("other")]));
    }
}

#[cfg(test)]
mod backoff_tests {
    use super::*;

    #[test]
    fn next_tick_backoff_doubles_and_caps_at_max_tick_sleep() {
        let mut backoff = None;
        let expected = [
            Duration::from_millis(250),
            Duration::from_millis(500),
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4),
            MAX_TICK_SLEEP,
            MAX_TICK_SLEEP,
        ];
        for want in expected {
            let next = next_tick_backoff(backoff);
            assert_eq!(next, want);
            backoff = Some(next);
        }
    }
}
