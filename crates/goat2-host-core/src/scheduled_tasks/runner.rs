//! Background ticker loop, CRUD service API, and non-blocking Host dispatch runner
//! for scheduled tasks.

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
    BotRole, DeliveryOutcome, InputId, InputMode, InputSource, LatestRunOutcome, LogEvent,
    ModelSelection, NotificationSource, NotifyKind, ProjectId, RunId, RunOutcome, ThreadId,
    ThreadKind, ThreadStatus, TurnItemBody, UserNotified,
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
    CreateTaskRequest, DEFAULT_DELIVERIES_LIMIT, LastRunRecord, LastRunStatus, NewWebhookDelivery,
    RunNowOutcome, RunSettlement, ScheduleClock, ScheduleError, StoredNotificationPolicy,
    StoredSchedule, StoredTiming, TaskRecord, TaskView, UpdateTaskRequest, WebhookDeliveryRecord,
    WebhookDeliveryView, compute_next_run_for, digest_webhook_secret, is_scheduled_firing_id,
    system_clock,
};

/// Upper bound on ticker sleep duration so injected clocks or external wakeups never stall long.
const MAX_TICK_SLEEP: Duration = Duration::from_secs(5);
/// Initial backoff delay when the ticker encounters a store error or an empty claim on a due task.
const TICK_ERROR_BACKOFF_INITIAL: Duration = Duration::from_millis(250);
/// Interval between periodic non-blocking SQLite vacuum + WAL checkpoint passes.
const STORE_MAINTENANCE_INTERVAL_MS: i64 = 5 * 60 * 1000;

fn next_tick_backoff(current: Option<Duration>) -> Duration {
    match current {
        None => TICK_ERROR_BACKOFF_INITIAL.min(MAX_TICK_SLEEP),
        Some(prev) => prev.saturating_mul(2).min(MAX_TICK_SLEEP),
    }
}

/// A deleted task's firings that may still wait in a thread's queue: (thread, firing ids).
pub(crate) type ScheduleWakes = Vec<(ThreadId, Vec<String>)>;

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

fn add_wake(wakes: &mut ScheduleWakes, thread: ThreadId, firing: &str) {
    match wakes.iter_mut().find(|(t, _)| *t == thread) {
        Some((_, ids)) if ids.iter().any(|id| id == firing) => {}
        Some((_, ids)) => ids.push(firing.to_owned()),
        None => wakes.push((thread, vec![firing.to_owned()])),
    }
}

/// In-flight scheduled task firing tracked for recursive-create prevention and manual coalescing.
#[derive(Debug, Clone)]
struct ActiveScheduledRun {
    task_id: String,
    thread_id: ThreadId,
    input_id: Option<InputId>,
    run_id: Option<RunId>,
    fresh_thread: bool,
    webhook: bool,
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
        let is_active_match = |tid: &ThreadId, rid: Option<&RunId>| -> bool {
            let fold = host.inner.store.fold(tid);
            for entry in &active_snapshot {
                if &entry.thread_id != tid {
                    continue;
                }
                if let Some(target_rid) = rid {
                    if entry.run_id.as_ref() == Some(target_rid) {
                        return true;
                    }
                    if entry.fresh_thread && entry.run_id.is_none() {
                        return true;
                    }
                    if let (Some(input_id), Some(fold)) = (entry.input_id.as_ref(), fold.as_ref())
                        && fold.active_run_id.as_ref() == Some(target_rid)
                        && fold.active_run_input_ids.contains(input_id)
                    {
                        return true;
                    }
                } else {
                    return true;
                }
            }
            false
        };
        if is_active_match(thread_id, Some(run_id)) {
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
            const MAX_ANCESTRY_DEPTH: usize = 16;
            let mut visited: HashSet<ThreadId> = HashSet::new();
            let mut cur_tid = start_tid;
            let mut cur_rid: Option<RunId> = Some(start_rid);

            for _ in 0..MAX_ANCESTRY_DEPTH {
                if !visited.insert(cur_tid.clone()) {
                    break;
                }
                if descendants_snapshot.contains(&cur_tid) {
                    return Ok(true);
                }
                let lines = store.read_after(&cur_tid, 0).map_err(|_| ())?;
                let mut scheduled_inputs: HashSet<InputId> = HashSet::new();
                let mut first_input_is_scheduled: Option<bool> = None;
                for line in &lines {
                    match &line.event {
                        LogEvent::InputAccepted(input) => {
                            let is_sched = input.from == InputSource::System
                                && is_scheduled_firing_id(&input.client_request_id);
                            if first_input_is_scheduled.is_none() {
                                first_input_is_scheduled = Some(is_sched);
                            }
                            if is_sched {
                                scheduled_inputs.insert(input.input_id.clone());
                            }
                        }
                        LogEvent::RunStarted(started)
                            if cur_rid.as_ref() == Some(&started.run_id)
                                && started
                                    .input_ids
                                    .iter()
                                    .any(|id| scheduled_inputs.contains(id)) =>
                        {
                            return Ok(true);
                        }
                        LogEvent::InputDelivered(delivered)
                            if cur_rid.as_ref() == Some(&delivered.run_id)
                                && scheduled_inputs.contains(&delivered.input_id) =>
                        {
                            return Ok(true);
                        }
                        _ => {}
                    }
                }
                // For an ancestor reached via `launched_by` without a recorded `run_id`,
                // treat a fresh scheduled thread (whose first input was a scheduled firing)
                // as scheduled origin.
                if cur_rid.is_none() && first_input_is_scheduled == Some(true) {
                    return Ok(true);
                }

                let Some(card) = store.card(&cur_tid) else {
                    break;
                };
                if let Some(parent_ref) = card.parent {
                    let parent_tid = parent_ref.thread_id;
                    let parent_rid = parse_parent_run_from_item_id(parent_ref.by_item_id.as_str())
                        .or_else(|| find_parent_run_for_child(&store, &parent_tid, &cur_tid));
                    if active_snapshot.iter().any(|entry| {
                        entry.thread_id == parent_tid
                            && match parent_rid.as_ref() {
                                Some(rid) => {
                                    entry.run_id.as_ref() == Some(rid)
                                        || (entry.fresh_thread && entry.run_id.is_none())
                                }
                                None => true,
                            }
                    }) {
                        return Ok(true);
                    }
                    cur_tid = parent_tid;
                    cur_rid = parent_rid;
                } else if let Some(lineage) = card.launched_by
                    && lineage.environment_id.is_none()
                {
                    let launcher_tid = ThreadId::new(lineage.thread_id.as_str().to_owned());
                    let launcher_rid = lineage
                        .run_id
                        .as_ref()
                        .map(|r| RunId::new(r.as_str().to_owned()));
                    if active_snapshot.iter().any(|entry| {
                        entry.thread_id == launcher_tid
                            && match launcher_rid.as_ref() {
                                Some(rid) => {
                                    entry.run_id.as_ref() == Some(rid)
                                        || (entry.fresh_thread && entry.run_id.is_none())
                                }
                                None => true,
                            }
                    }) {
                        return Ok(true);
                    }
                    cur_tid = launcher_tid;
                    cur_rid = launcher_rid;
                } else {
                    break;
                }
            }
            Ok(false)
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
        let id = crate::util::new_id("sched");
        let timing = StoredTiming::default();
        let next_run_at_ms = if req.enabled {
            compute_next_run_for(&id, &schedule, &timing, now_ms)
        } else {
            None
        };

        let record = TaskRecord {
            id,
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
            timing,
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
                compute_next_run_for(&existing.id, &next_schedule, &existing.timing, now_ms)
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

    /// Drain the durable gateway outbox. The host owns this task and restarts it on startup.
    pub fn start_webhook_consumer(
        self: &Arc<Self>,
        host: &Host,
        gateway: Arc<crate::gateway::store::GatewayStore>,
    ) {
        let service = self.clone();
        let host_clone = host.clone();
        let handle = tokio::spawn(async move {
            while !host_clone.is_shutting_down() {
                match gateway.pending_webhooks(64) {
                    Ok(deliveries) => {
                        for delivery in deliveries {
                            if host_clone.is_shutting_down() {
                                break;
                            }
                            match service.accept_webhook(&host_clone, &delivery).await {
                                Ok(()) => {
                                    if let Err(err) =
                                        gateway.complete_webhook(&delivery.delivery_id)
                                    {
                                        tracing::warn!(
                                            kind = err.kind(),
                                            "webhook outbox completion failed"
                                        );
                                    }
                                }
                                Err(err) => tracing::warn!(%err, "webhook admission deferred"),
                            }
                        }
                    }
                    Err(err) => tracing::warn!(kind = err.kind(), "webhook outbox read failed"),
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        host.track(&handle);
    }

    pub(crate) async fn accept_webhook(
        &self,
        host: &Host,
        delivery: &crate::gateway::store::PendingWebhook,
    ) -> Result<(), ScheduleError> {
        let Some(mut task) = self.get_task(&delivery.webhook_id)? else {
            self.store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .fail_orphan_webhook(&delivery.delivery_id, &delivery.webhook_id)?;
            tracing::warn!(task_id = %delivery.webhook_id, "webhook delivery refused: scheduled task not found");
            return Ok(());
        };
        let received_at_ms = i64::try_from(delivery.received_at_ms)
            .map_err(|_| ScheduleError::Internal("invalid webhook timestamp".into()))?;
        let record = WebhookDeliveryRecord {
            id: delivery.delivery_id.clone(),
            task_id: task.id.clone(),
            received_at_ms,
            method: "POST".into(),
            content_type: None,
            body_bytes: delivery.body.len() as u64,
            outcome: "pending".into(),
            signature_verified: true,
            pending_window: Some(true),
            firing_accepted: Some(false),
            missing_fields: Vec::new(),
            error: None,
        };
        let (state, target) = self
            .store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .intake_webhook(&record)?;
        if state != "pending" {
            return Ok(());
        }
        if !task.enabled || !task.schedule.is_webhook() {
            self.store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finish_webhook(
                    &delivery.delivery_id,
                    false,
                    Some("scheduled webhook task disabled or invalid"),
                )?;
            return Ok(());
        }
        let filters = match &task.schedule {
            StoredSchedule::Webhook { filters, .. } => filters.as_deref().unwrap_or(&[]),
            _ => unreachable!(),
        };
        let filtered = super::webhook_template::failed_filter(filters, delivery).is_some();
        let (prompt, missing) = super::webhook_template::render(
            &task.prompt,
            delivery,
            &uuid::Uuid::new_v4().simple().to_string(),
        );
        self.store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .prepare_webhook(
                &delivery.delivery_id,
                &missing,
                filtered,
                delivery.headers.get("content-type").map(String::as_str),
            )?;
        if filtered {
            return Ok(());
        }
        task.prompt = prompt;
        if let Some(target) = target {
            let tid = ThreadId::new(target.clone());
            if host.inner.store.card(&tid).is_some() {
                let lines = host.inner.store.read_after(&tid, 0).map_err(|_| {
                    ScheduleError::Internal("cannot inspect prior webhook admission".into())
                })?;
                if lines.iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id == delivery.delivery_id)) {
                    let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                    let current = store.get_task(&task.id)?;
                    if current.as_ref().is_some_and(|current| !current.recent_runs.iter().any(|run| run.firing_id == delivery.delivery_id)) {
                        let now = self.now_ms();
                        let recovered = LastRunRecord {
                            firing_id: delivery.delivery_id.clone(), run_id: None, thread_id: Some(target.clone()),
                            status: "failed".into(), dispatch_status: "accepted".into(),
                            requested_at: format_rfc3339_ms(received_at_ms), dispatched_at: Some(format_rfc3339_ms(now)),
                            completed_at: Some(format_rfc3339_ms(now)),
                            error: Some("host restarted after input admission; turn outcome is unknown".into()), notification_suppressed: None,
nothing_to_do: None,
                        };
                        store.record_dispatch_failed(&task.id, now, recovered, "host restarted after input admission; turn outcome is unknown")?;
                    }
                    store.finish_webhook(&delivery.delivery_id, true, None)?;
                    return Ok(());
                }
                task.bound_thread_id = Some(target);
            } else if task.bound_thread_id.is_some() {
                self.store
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .finish_webhook(
                        &delivery.delivery_id,
                        false,
                        Some("webhook target is unavailable"),
                    )?;
                return Ok(());
            }
        } else if task.bound_thread_id.is_none() {
            // The target id is deterministic and committed before creation, closing the crash
            // window between a new thread's durable creation and recording its identity.
            let target = format!("thr-{}", delivery.delivery_id);
            self.store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .webhook_target(&delivery.delivery_id, &target)?;
            if host
                .inner
                .store
                .card(&ThreadId::new(target.clone()))
                .is_some()
            {
                task.bound_thread_id = Some(target);
            }
        }
        let result = self
            .dispatch_task_inner(
                host,
                task,
                self.now_ms(),
                Some(&delivery.delivery_id),
                false,
            )
            .await;
        match result {
            Ok(_) => self
                .store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finish_webhook(&delivery.delivery_id, true, None)?,
            Err(ScheduleError::Conflict(_)) => {
                return Err(ScheduleError::Conflict("webhook task dispatch busy".into()));
            }
            Err(err) => {
                // Internal failures may follow actor admission, including a scheduler DB error.
                // Retry reconciliation against the persisted target log instead of marking failure.
                if matches!(&err, ScheduleError::Internal(_)) {
                    return Err(err);
                }
                self.store
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .finish_webhook(
                        &delivery.delivery_id,
                        false,
                        Some("scheduled webhook dispatch refused or failed"),
                    )?;
            }
        }
        Ok(())
    }

    async fn ticker_loop(self: Arc<Self>, host: Host) {
        let mut last_maintenance_ms = self.now_ms();
        let mut error_backoff: Option<Duration> = None;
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
                store.earliest_next_run_ms()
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
                self.tick_claim_attempts.fetch_add(1, Ordering::SeqCst);
                let claim_result = {
                    let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
                    store.claim_due_tasks(now_ms)
                };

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

    async fn dispatch_task_inner(
        &self,
        host: &Host,
        task: TaskRecord,
        now_ms: i64,
        webhook_id: Option<&str>,
        automatic: bool,
    ) -> Result<RunNowOutcome, ScheduleError> {
        if host.is_shutting_down() {
            return Err(ScheduleError::Internal("host is shutting down".to_owned()));
        }

        let guard = DispatchGuard::acquire(&self.dispatching, &self.dispatch_done, &task.id)
            .ok_or_else(|| {
                ScheduleError::Conflict(format!(
                    "scheduled task '{}' is already dispatching",
                    task.id
                ))
            })?;

        self.dispatch_task_with_guard(host, task, now_ms, webhook_id, guard, automatic)
            .await
    }

    /// Record a firing that failed before its run started; an automatic one gets its retry.
    fn record_failed_firing(
        &self,
        task: &TaskRecord,
        now_ms: i64,
        failed_run: LastRunRecord,
        err_msg: &str,
        automatic: bool,
    ) {
        let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        let _ = store.record_dispatch_failed(&task.id, now_ms, failed_run, err_msg);
        if automatic {
            quiet::apply_failure_backoff(
                &mut store,
                &task.id,
                self.now_ms(),
                (&task.schedule, &task.timing),
            );
        }
    }

    async fn dispatch_task_with_guard(
        &self,
        host: &Host,
        task: TaskRecord,
        now_ms: i64,
        webhook_id: Option<&str>,
        _guard: DispatchGuard,
        automatic: bool,
    ) -> Result<RunNowOutcome, ScheduleError> {
        if host.is_shutting_down() {
            return Err(ScheduleError::Internal("host is shutting down".to_owned()));
        }
        // A task deleted after its claim never fires (checked under the guard purge_wakes awaits).
        if (self.store.lock().unwrap_or_else(|p| p.into_inner()))
            .get_task(&task.id)?
            .is_none()
        {
            return Err(ScheduleError::NotFound(format!(
                "scheduled task '{}' was deleted",
                task.id
            )));
        }

        let firing_id = webhook_id
            .map(str::to_owned)
            .unwrap_or_else(|| crate::util::new_id("fire"));
        let requested_at = format_rfc3339_ms(now_ms);
        let is_fresh_thread = task.bound_thread_id.is_none();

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
                        requested_at,
                        dispatched_at: None,
                        completed_at: Some(format_rfc3339_ms(self.now_ms())),
                        error: Some(err_msg.to_owned()),
                        notification_suppressed: None,
                        nothing_to_do: None,
                    };
                    self.record_failed_firing(&task, now_ms, failed_run, err_msg, automatic);
                    return Err(ScheduleError::NotFound(format!(
                        "bound thread '{}' not found",
                        bound_id
                    )));
                }
                if crate::bot::registry::bot_of_thread(host, &tid)
                    .is_some_and(|b| b.archived_at.is_some())
                {
                    let err_msg = "bound bot is archived";
                    let failed_run = LastRunRecord {
                        firing_id: firing_id.clone(),
                        run_id: None,
                        thread_id: Some(bound_id.clone()),
                        status: "failed".to_owned(),
                        dispatch_status: "failed".to_owned(),
                        requested_at: requested_at.clone(),
                        dispatched_at: None,
                        completed_at: Some(format_rfc3339_ms(self.now_ms())),
                        error: Some(err_msg.to_owned()),
                        notification_suppressed: None,
                        nothing_to_do: None,
                    };
                    self.record_failed_firing(&task, now_ms, failed_run, err_msg, automatic);
                    return Err(ScheduleError::PermissionDenied(
                        "bound bot is archived; restore the bot before running this scheduled task"
                            .to_owned(),
                    ));
                }
                (tid, None)
            }
            None => {
                let (cwd, selection, runtime_mode, project_id) =
                    match resolve_new_thread_defaults(host, &task) {
                        Ok(resolved) => resolved,
                        Err(err) => {
                            let err_msg = err.to_string();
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
                            self.record_failed_firing(
                                &task, now_ms, failed_run, &err_msg, automatic,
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
                    self.record_failed_firing(&task, now_ms, failed_run, &err_msg, automatic);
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
            self.store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .webhook_target(delivery_id, target_tid.as_str())?;
        }

        // Track this firing before sending `Msg::Input` so any immediate tool call on a fresh
        // scheduled thread is immediately recognized as a scheduled task run.
        let active_run_guard = ActiveRunGuard::register(
            &self.active_runs,
            task.id.clone(),
            firing_id.clone(),
            target_tid.clone(),
            is_fresh_thread,
            webhook_id.is_some(),
        );

        // Subscribe to thread events and card updates BEFORE sending Msg::Input so we cannot
        // miss a fast completion.
        let card_rx = host.inner.cards_tx.subscribe();
        let (live_rx, _) = host.watch(&target_tid);

        let input = NewInput {
            context_records: Vec::new(),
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
            model_override: None,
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
                requested_at,
                dispatched_at: None,
                completed_at: Some(format_rfc3339_ms(self.now_ms())),
                error: Some(err_msg.clone()),
                notification_suppressed: None,
                nothing_to_do: None,
            };
            self.record_failed_firing(&task, now_ms, failed_run, &err_msg, automatic);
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
                self.record_failed_firing(&task, now_ms, failed_run, &err_msg, automatic);
                return Err(ScheduleError::PermissionDenied(err_msg));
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
                self.record_failed_firing(&task, now_ms, failed_run, &err_msg, automatic);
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
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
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
            if let Some((succeeded, error)) =
                check_already_settled(&watch_host, &thread_id, &input_id, tracked_run_id.as_ref())
            {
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
                                    &watch_host,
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
                                    &watch_host,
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

/// Extract the parent `RunId` encoded in `ParentRef::by_item_id` (`mcp:<run_id>:thread.start:...`).
fn parse_parent_run_from_item_id(by_item_id: &str) -> Option<RunId> {
    let rest = by_item_id.strip_prefix("mcp:")?;
    let (run_id, _) = rest.split_once(":thread.start:")?;
    (!run_id.is_empty()).then(|| RunId::new(run_id.to_owned()))
}

/// Find the parent `RunId` that was active when `ChildStarted { child_thread_id }` was appended.
fn find_parent_run_for_child(
    store: &Arc<dyn crate::store::ThreadStore>,
    parent_tid: &ThreadId,
    child_tid: &ThreadId,
) -> Option<RunId> {
    let lines = store.read_after(parent_tid, 0).ok()?;
    let mut active_run: Option<RunId> = None;
    for line in &lines {
        match &line.event {
            LogEvent::RunStarted(started) => active_run = Some(started.run_id.clone()),
            LogEvent::RunFinished(finished) if active_run.as_ref() == Some(&finished.run_id) => {
                active_run = None;
            }
            LogEvent::ChildStarted(child) if &child.child_thread_id == child_tid => {
                return active_run;
            }
            _ => {}
        }
    }
    None
}

/// One dispatched firing the run watcher settles.
struct WatchedFiring {
    task_id: String,
    task_title: String,
    notification_policy: StoredNotificationPolicy,
    firing_id: String,
    thread_id: ThreadId,
    /// A ticker firing (failures retry with backoff); manual and webhook firings are not.
    automatic: bool,
    /// The schedule and timing the firing ran under (a stale failure schedules no retry).
    fired_with: (StoredSchedule, StoredTiming),
}

async fn finish_watched_run(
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

async fn read_run_reply_and_notified(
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

/// Log lines a backward read of a run takes per page.
const RUN_READ_PAGE: usize = 256;

/// The run's last top-level assistant text and whether its result was notified, read backward
/// from the head down to the run's own `run.started` (P1-03.7 (c), the upstream t3code invariant
/// of `88df74df7a` #48256: finding a scheduled turn reads that turn, never the thread's run
/// history). Every line of a run comes after its start, and a run id starts once (actor.rs
/// `new_id("run")`), so the answer equals a scan of the whole log. A read error answers nothing,
/// as that scan did.
pub(crate) fn run_reply_and_notified(
    store: &dyn crate::store::ThreadStore,
    thread: &ThreadId,
    run: &RunId,
) -> (Option<String>, bool) {
    let mut reply: Option<String> = None;
    let mut notified = false;
    let Some(head) = store.last_seq(thread) else {
        return (None, false);
    };
    let mut before = head.saturating_add(1);
    loop {
        let Ok((lines, more, first)) = store.read_page_cursor(thread, before, RUN_READ_PAGE) else {
            return (None, false);
        };
        for line in lines.iter().rev() {
            match &line.event {
                LogEvent::RunStarted(started) if &started.run_id == run => {
                    return (reply, notified);
                }
                LogEvent::ItemCompleted(done)
                    if &done.run_id == run && done.item.parent_item_id.is_none() =>
                {
                    if reply.is_none()
                        && let TurnItemBody::AssistantMessage { text, .. } = &done.item.body
                    {
                        reply = Some(text.clone());
                    }
                }
                LogEvent::UserNotified(n)
                    if n.run_id.as_ref() == Some(run) && n.kind == NotifyKind::Result =>
                {
                    notified = true;
                }
                _ => {}
            }
        }
        match first {
            Some(first) if more && first < before => before = first,
            _ => return (reply, notified),
        }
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

pub(crate) fn resolve_new_thread_defaults(
    host: &Host,
    task: &TaskRecord,
) -> Result<
    (
        String,
        ModelSelection,
        goat2_contracts::RuntimeMode,
        Option<ProjectId>,
    ),
    ScheduleError,
> {
    let project_id_opt = if !task.project_id.trim().is_empty() && task.project_id != "default" {
        Some(ProjectId::new(task.project_id.clone()))
    } else {
        None
    };

    let project = project_id_opt.as_ref().and_then(|pid| {
        host.inner
            .forge
            .projects()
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

    let catalog = host.inner.providers.current();
    let provider_enabled = |instance_id: &str| -> bool {
        if let Some(list) = catalog.as_ref() {
            return list
                .iter()
                .find(|e| e.instance_id.as_str() == instance_id)
                .is_some_and(|e| e.enabled);
        }
        host.inner
            .providers
            .instance(instance_id)
            .is_some_and(|i| i.enabled)
    };

    let model_selection = task
        .creator_model_selection
        .clone()
        .filter(|sel| provider_enabled(sel.instance_id.as_str()))
        .or_else(|| {
            project
                .and_then(|p| p.default_model_selection)
                .filter(|sel| provider_enabled(sel.instance_id.as_str()))
        })
        .or_else(|| {
            catalog
                .as_deref()
                .and_then(crate::bot::models::best_provider_selection)
        })
        .or_else(|| {
            host.bots_snapshot()
                .into_iter()
                .find(|b| b.role == BotRole::Main)
                .map(|b| b.default_model_selection)
                .filter(|sel| provider_enabled(sel.instance_id.as_str()))
        })
        .ok_or_else(|| {
            ScheduleError::InvalidRequest(
                "no enabled provider configured for scheduled task".to_owned(),
            )
        })?;

    let runtime_mode = task
        .creator_runtime_mode
        .clone()
        .unwrap_or(DEFAULT_RUNTIME_MODE);

    Ok((cwd, model_selection, runtime_mode, project_id_opt))
}

/// RAII guard clearing `ScheduledTaskService::running` when the ticker task exits or is aborted.
struct RunningGuard(Arc<AtomicBool>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// RAII guard tracking an in-flight scheduled firing so recursive `schedule.create` is blocked
/// throughout the run and cleaned up automatically when the run settles or is aborted.
struct ActiveRunGuard {
    map: Arc<Mutex<HashMap<String, ActiveScheduledRun>>>,
    firing_id: String,
}

impl ActiveRunGuard {
    fn register(
        map: &Arc<Mutex<HashMap<String, ActiveScheduledRun>>>,
        task_id: String,
        firing_id: String,
        thread_id: ThreadId,
        fresh_thread: bool,
        webhook: bool,
    ) -> Self {
        let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(
            firing_id.clone(),
            ActiveScheduledRun {
                task_id,
                thread_id,
                input_id: None,
                run_id: None,
                fresh_thread,
                webhook,
            },
        );
        Self {
            map: Arc::clone(map),
            firing_id,
        }
    }

    fn set_input_and_run(&self, input_id: &InputId, run_id: Option<&RunId>) {
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = guard.get_mut(&self.firing_id) {
            entry.input_id = Some(input_id.clone());
            if let Some(rid) = run_id {
                entry.run_id = Some(rid.clone());
            }
        }
    }

    fn set_run_id(&self, run_id: &RunId) {
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = guard.get_mut(&self.firing_id) {
            entry.run_id = Some(run_id.clone());
        }
    }
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(&self.firing_id);
    }
}

/// RAII guard preventing concurrent dispatches of the same scheduled task ID.
pub(crate) struct DispatchGuard {
    set: Arc<Mutex<HashSet<String>>>,
    done: Arc<Notify>,
    task_id: String,
}

impl DispatchGuard {
    fn acquire(
        set: &Arc<Mutex<HashSet<String>>>,
        done: &Arc<Notify>,
        task_id: &str,
    ) -> Option<Self> {
        let mut guard = set.lock().unwrap_or_else(|p| p.into_inner());
        if guard.insert(task_id.to_owned()) {
            Some(Self {
                set: Arc::clone(set),
                done: Arc::clone(done),
                task_id: task_id.to_owned(),
            })
        } else {
            None
        }
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        {
            let mut guard = self.set.lock().unwrap_or_else(|p| p.into_inner());
            guard.remove(&self.task_id);
        }
        self.done.notify_waiters();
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
