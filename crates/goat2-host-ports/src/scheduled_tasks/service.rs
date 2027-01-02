//! Pure store-backed scheduled task service (CRUD, persistence, origin checks, and shared
//! in-memory coordination state). The background ticker, dispatch runner, and webhook consumer
//! live above `goat2-host-core` in `goat2-host-scheduler` (P16-1 C1.4).

use std::collections::{HashMap, HashSet};
use std::path::Path;
#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{InputId, RunId, ThreadId};
use tokio::sync::Notify;

use crate::api::WsHost;
use crate::scheduled_tasks::edit::{new_task_record, updated_task_record};
use crate::scheduled_tasks::guards::ActiveScheduledRun;
#[cfg(any(test, feature = "test-support"))]
use crate::scheduled_tasks::guards::DispatchGuard;
use crate::scheduled_tasks::run_log::{active_run_matches, scheduled_ancestry};
use crate::scheduled_tasks::semantic_filter::EventClassifier;
use crate::scheduled_tasks::store::ScheduleStore;
use crate::scheduled_tasks::webhook_routing::StoredWebhookRouting;
use crate::scheduled_tasks::{
    CreateTaskRequest, DEFAULT_DELIVERIES_LIMIT, NewWebhookDelivery, ScheduleClock, ScheduleError,
    StoredTiming, TaskRecord, TaskView, UpdateTaskRequest, WebhookDeliveryRecord,
    WebhookDeliveryView, WebhookEndpointSync, compute_next_run_for, system_clock,
};
use goat2_host_gateway::gateway::store::PendingWebhook;

#[path = "service_rotation.rs"]
mod rotation;
pub use rotation::WebhookSecretRotation;

/// Called when a write leaves a `thread_event` routine enabled, after the write is stored and before
/// it returns (B-15: the thread event watcher subscribes before the routine is acknowledged, so no
/// thread change after that point is missed). Never called with the store lock held.
pub type ThreadEventOptInHook = Arc<dyn Fn() + Send + Sync>;

/// Host-owned scheduled task registry, persistence facade, and shared runner state.
pub struct ScheduledTaskService {
    store: Arc<Mutex<ScheduleStore>>,
    clock: ScheduleClock,
    wake: Arc<Notify>,
    dispatching: Arc<Mutex<HashSet<String>>>,
    dispatch_done: Arc<Notify>,
    running: Arc<AtomicBool>,
    active_runs: Arc<Mutex<HashMap<String, ActiveScheduledRun>>>,
    scheduled_descendants: Arc<Mutex<HashSet<ThreadId>>>,
    thread_event_hooks: Mutex<Vec<ThreadEventOptInHook>>,
    /// The installed webhook event classifier (B-06); `None` = the host's provider-backed default.
    event_classifier: Mutex<Option<Arc<dyn EventClassifier>>>,
    /// The ingress gateway's view of webhook routines, installed by the host.
    webhook_sync: std::sync::OnceLock<Arc<dyn WebhookEndpointSync>>,
    /// Data folder (legacy email trigger rule files); None for in-memory services.
    data_dir: Option<std::path::PathBuf>,
    /// Wakes the app event drain loop when a batch was queued.
    app_event_wake: Arc<Notify>,
    /// The host's catalog of app event connections, installed by the host.
    app_event_catalog: std::sync::OnceLock<Arc<dyn super::app_events::AppEventCatalogSource>>,
    /// Held from a routine write's commit through its gateway sync, so two overlapping writes
    /// reach the gateway in commit order and an older secret or token never overwrites a newer
    /// one. Never held while waiting on [Self::store]. Shared per data directory with Auto-Hub
    /// webhook exports ([super::webhook_transfer::owner_webhook_writes]).
    webhook_writes: Arc<Mutex<()>>,
    /// When the ticker may next ask the Hub to claim bot timers ([super::guards::HubClaimBackoff]).
    hub_claim_backoff: Mutex<super::guards::HubClaimBackoff>,
    /// The webhook routines whose endpoint was opened at their start ([Self::open_started]).
    pub(super) opened_starts: Mutex<super::starts::OpenedStarts>,
    #[cfg(any(test, feature = "test-support"))]
    tick_claim_attempts: Arc<AtomicU64>,
}

/// Fails a routing write that does not fit the task (B-06).
fn check_routing(
    task: &TaskRecord,
    routing: Option<StoredWebhookRouting>,
) -> Result<Option<StoredWebhookRouting>, ScheduleError> {
    let Some(routing) = routing.filter(|r| !r.is_default()) else {
        return Ok(None);
    };
    if !task.schedule.is_webhook() {
        return Err(ScheduleError::InvalidRequest(
            "semanticFilter and deliveryMode apply only to webhook schedules".into(),
        ));
    }
    routing
        .validate_and_normalize(task.bound_thread_id.as_deref())
        .map(Some)
        .map_err(ScheduleError::InvalidRequest)
}

impl ScheduledTaskService {
    /// Installs the webhook event classifier the runner and `schedule.test_filter` use instead of
    /// the host's provider-backed default (an embedder's own classifier, or a test double).
    pub fn set_event_classifier(&self, classifier: Arc<dyn EventClassifier>) {
        *self
            .event_classifier
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(classifier);
    }

    /// The installed webhook event classifier, if any.
    pub fn event_classifier(&self) -> Option<Arc<dyn EventClassifier>> {
        self.event_classifier
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// A task's webhook routing (B-06); `None` when unset.
    pub fn webhook_routing(
        &self,
        task_id: &str,
    ) -> Result<Option<StoredWebhookRouting>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        store.webhook_routing(task_id)
    }

    pub(super) fn webhook_signing_secret(
        &self,
        task_id: &str,
    ) -> Option<super::webhook_scrub::WebhookSecret> {
        self.webhook_sync.get()?.signing_secret(task_id)
    }

    /// The whole address a relay serves for the routine. It lets anyone in who has it.
    pub(super) fn public_webhook_address(&self, record: &TaskRecord) -> Option<String> {
        let sync = self.webhook_sync.get()?;
        sync.public_address(record).map(|address| address.0)
    }

    fn view_of(
        &self,
        store: &ScheduleStore,
        record: &TaskRecord,
    ) -> Result<TaskView, ScheduleError> {
        let mut view = record.to_view();
        if record.schedule.is_webhook() {
            view.webhook_routing = store.webhook_routing(&record.id)?;
            view.webhook_public_address = self
                .public_webhook_address(record)
                .map(super::webhook_model::WebhookPath);
        }
        super::service_resilience::attach_resilience_view(store, record, &mut view)?;
        Ok(view)
    }

    /// Underlying SQLite schedule store.
    pub fn store(&self) -> &Arc<Mutex<ScheduleStore>> {
        &self.store
    }

    /// Configured schedule clock.
    pub fn clock(&self) -> &ScheduleClock {
        &self.clock
    }

    /// Background ticker wakeup notifier.
    pub fn wake(&self) -> &Arc<Notify> {
        &self.wake
    }

    /// Set of task IDs currently being dispatched.
    pub fn dispatching(&self) -> &Arc<Mutex<HashSet<String>>> {
        &self.dispatching
    }

    /// Notifier fired whenever a dispatch guard releases.
    pub fn dispatch_done(&self) -> &Arc<Notify> {
        &self.dispatch_done
    }

    /// Flag indicating whether the background ticker loop is active.
    pub fn running(&self) -> &Arc<AtomicBool> {
        &self.running
    }

    /// In-memory active scheduled runs keyed by firing ID.
    pub fn active_runs(&self) -> &Arc<Mutex<HashMap<String, ActiveScheduledRun>>> {
        &self.active_runs
    }

    /// Carry the Bot guard's decision past removal of the internal reply sink.
    /// A firing registers before admission. Until it learns its run id, retain
    /// candidate decisions by exact id, never by thread alone. Dropping the
    /// firing also drops these marks.
    pub fn withhold_bot_result(&self, thread: &ThreadId, run: &RunId) {
        let mut active = self.active_runs.lock().unwrap_or_else(|p| p.into_inner());
        for entry in active.values_mut() {
            if &entry.thread_id == thread && entry.run_id.as_ref().is_none_or(|id| id == run) {
                entry.withheld_runs.insert(run.clone());
            }
        }
    }

    pub fn bot_result_withheld(&self, firing: &str, run: &RunId) -> bool {
        self.active_runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(firing)
            .is_some_and(|entry| entry.withheld_runs.contains(run))
    }

    /// Descendant threads spawned by scheduled runs.
    pub fn scheduled_descendants(&self) -> &Arc<Mutex<HashSet<ThreadId>>> {
        &self.scheduled_descendants
    }

    /// When the ticker may next ask the Hub to claim bot timers.
    pub fn hub_claim_backoff(&self) -> &Mutex<super::guards::HubClaimBackoff> {
        &self.hub_claim_backoff
    }

    /// Counter of ticker claim attempts in tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn tick_claim_attempts(&self) -> &Arc<AtomicU64> {
        &self.tick_claim_attempts
    }

    /// Whether one of the captured system inputs belongs to an active webhook firing.
    pub fn memory_is_webhook_input(&self, thread: &ThreadId, inputs: &[InputId]) -> bool {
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
            opened_starts: Mutex::default(),
            clock,
            wake: Arc::new(Notify::new()),
            dispatching: Arc::new(Mutex::new(HashSet::new())),
            dispatch_done: Arc::new(Notify::new()),
            running: Arc::new(AtomicBool::new(false)),
            active_runs: Arc::new(Mutex::new(HashMap::new())),
            scheduled_descendants: Arc::new(Mutex::new(HashSet::new())),
            thread_event_hooks: Mutex::new(Vec::new()),
            event_classifier: Mutex::new(None),
            webhook_sync: std::sync::OnceLock::new(),
            data_dir: Some(data_dir.to_path_buf()),
            app_event_wake: Arc::new(Notify::new()),
            app_event_catalog: std::sync::OnceLock::new(),
            webhook_writes: super::webhook_transfer::owner_webhook_writes(data_dir),
            hub_claim_backoff: Mutex::default(),
            #[cfg(any(test, feature = "test-support"))]
            tick_claim_attempts: Arc::new(AtomicU64::new(0)),
        }))
    }

    /// Create an isolated in-memory service (for unit tests).
    pub fn in_memory(clock: Option<ScheduleClock>) -> Result<Arc<Self>, ScheduleError> {
        let store = ScheduleStore::open_in_memory()?;
        Ok(Arc::new(Self {
            store: Arc::new(Mutex::new(store)),
            opened_starts: Mutex::default(),
            clock: clock.unwrap_or_else(system_clock),
            wake: Arc::new(Notify::new()),
            dispatching: Arc::new(Mutex::new(HashSet::new())),
            dispatch_done: Arc::new(Notify::new()),
            running: Arc::new(AtomicBool::new(false)),
            active_runs: Arc::new(Mutex::new(HashMap::new())),
            scheduled_descendants: Arc::new(Mutex::new(HashSet::new())),
            thread_event_hooks: Mutex::new(Vec::new()),
            event_classifier: Mutex::new(None),
            webhook_sync: std::sync::OnceLock::new(),
            data_dir: None,
            app_event_wake: Arc::new(Notify::new()),
            app_event_catalog: std::sync::OnceLock::new(),
            webhook_writes: Arc::new(Mutex::new(())),
            hub_claim_backoff: Mutex::default(),
            #[cfg(any(test, feature = "test-support"))]
            tick_claim_attempts: Arc::new(AtomicU64::new(0)),
        }))
    }

    /// Data folder of a persistent service.
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// Wakes the app event drain loop.
    pub fn app_event_wake(&self) -> &Arc<Notify> {
        &self.app_event_wake
    }

    /// Installs the host's app event catalog once.
    pub fn install_app_event_catalog(
        &self,
        source: Arc<dyn super::app_events::AppEventCatalogSource>,
    ) {
        let _ = self.app_event_catalog.set(source);
    }

    pub fn app_event_catalog_source(
        &self,
    ) -> Option<&Arc<dyn super::app_events::AppEventCatalogSource>> {
        self.app_event_catalog.get()
    }

    /// Whether the background ticker loop is currently running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Wake any waiters (ticker loop or serialized `run_now` callers) when the host shuts down.
    pub fn notify_shutdown(&self) {
        self.dispatch_done.notify_waiters();
        self.wake.notify_waiters();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn acquire_dispatch_guard_for_test(&self, task_id: &str) -> DispatchGuard {
        DispatchGuard::acquire(&self.dispatching, &self.dispatch_done, task_id)
            .expect("dispatch guard should be available in test")
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn tick_claim_attempts_for_test(&self) -> u64 {
        self.tick_claim_attempts.load(Ordering::SeqCst)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn reset_tick_claim_attempts_for_test(&self) {
        self.tick_claim_attempts.store(0, Ordering::SeqCst);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn task_record_for_test(&self, id: &str) -> TaskRecord {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        store.get_task(id).unwrap().unwrap()
    }

    /// Mark a child or launched thread spawned during a scheduled task run so it cannot bypass
    /// the recursive scheduling hard-block.
    pub fn mark_scheduled_descendant(&self, thread_id: ThreadId) {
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
        host: &dyn WsHost,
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
        let store = host.store();
        if active_run_matches(store.as_ref(), &active_snapshot, thread_id, Some(run_id)) {
            return Ok(true);
        }

        // Durable check: inspect the thread log and walk `parent` / `launched_by` ancestry
        // (fail-closed on any log read error).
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

    /// Registers a [ThreadEventOptInHook].
    pub fn add_thread_event_hook(&self, hook: ThreadEventOptInHook) {
        self.thread_event_hooks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(hook);
    }

    /// Runs the [ThreadEventOptInHook]s when `opted_in` (a write left a `thread_event` routine on).
    fn thread_event_opt_in(&self, opted_in: bool) {
        if !opted_in {
            return;
        }
        let hooks = self
            .thread_event_hooks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        for hook in hooks {
            hook();
        }
    }

    /// Serializes routine writes with their gateway sync ([Self::webhook_writes]).
    pub(super) fn webhook_write_guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.webhook_writes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Install the ingress gateway's sync (once; later calls are ignored).
    pub fn install_webhook_sync(&self, sync: Arc<dyn WebhookEndpointSync>) {
        let _ = self.webhook_sync.set(sync);
    }

    /// Push the stored state of each task to the gateway. A failure here follows a committed
    /// write, so it says the routine was saved and asks to save again.
    pub(super) fn sync_webhook_endpoints(
        &self,
        ids: &[String],
        new_secret: Option<&str>,
    ) -> Result<(), ScheduleError> {
        let Some(sync) = self.webhook_sync.get() else {
            return Ok(());
        };
        for id in ids {
            let task = self.get_task(id)?;
            sync.sync(id, task.as_ref(), new_secret).map_err(|reason| {
                ScheduleError::Internal(format!(
                    "the routine was saved, but its webhook endpoint was not ({reason}); save it again"
                ))
            })?;
        }
        Ok(())
    }

    /// [Self::sync_webhook_endpoints] for bulk lifecycle writes (bot pause, restore, delete) that
    /// must not fail after commit: a failure is logged and the next boot reconciles it.
    pub(super) fn sync_webhook_endpoints_logged(&self, ids: &[String]) {
        for id in ids {
            if let Err(err) = self.sync_webhook_endpoints(std::slice::from_ref(id), None) {
                // A started routine may be left held: the ticker opens it again.
                (self.opened_starts.lock().unwrap_or_else(|p| p.into_inner())).remove(id);
                tracing::warn!(task_id = %id, %err, "webhook endpoint sync after a bulk routine change failed");
            }
        }
    }

    /// Persist a new scheduled task immediately and wake the ticker without blocking on any turn.
    pub fn create_task(&self, req: CreateTaskRequest) -> Result<TaskView, ScheduleError> {
        self.create_task_of(req, false)
    }

    /// The same for a task that somebody other than the owner may have made. The threads it begins name nobody, so it is
    /// noted before the task can run.
    pub fn create_task_of(
        &self,
        req: CreateTaskRequest,
        is_outside: bool,
    ) -> Result<TaskView, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let new_secret = req.webhook_secret.clone();
        let routing = req.webhook_routing.clone();
        let record = new_task_record(req, || self.now_ms())?;
        let routing = check_routing(&record, routing)?;
        let view = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            if is_outside {
                store.set_outside_origin(&record.id, true)?;
            }
            store.write_task_with_routing(&record, true, Some(routing.as_ref()))?;
            self.view_of(&store, &record)?
        };
        self.poke();
        if record.schedule.is_webhook() {
            self.sync_webhook_endpoints(std::slice::from_ref(&record.id), new_secret.as_deref())?;
            return self.get_task_view(&record.id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{}' not found", record.id))
            });
        }
        self.thread_event_opt_in(view.enabled && view.schedule.is_thread_event());
        Ok(view)
    }

    /// List scheduled tasks, optionally filtered by `project_id`.
    pub fn list_tasks(&self, project_id: Option<&str>) -> Result<Vec<TaskView>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        let rows = store.list_tasks(project_id)?;
        rows.iter().map(|row| self.view_of(&store, row)).collect()
    }

    /// The tasks a thread of `project_id` may change, run and delete ([TaskRecord::manageable_from]).
    pub fn list_manageable_tasks(&self, project_id: &str) -> Result<Vec<TaskView>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        let rows = store.list_tasks(None)?;
        rows.iter()
            .filter(|task| task.manageable_from(project_id))
            .map(|row| self.view_of(&store, row))
            .collect()
    }

    /// The tasks app clients list over WebSocket (`list_scheduled_tasks`): every kind but the event
    /// kinds `mcp_event` and `thread_event`. B-15 ships behind this switch: the web, mobile and
    /// desktop routine screens cannot show them yet, and an older client fails to decode a whole
    /// list holding an unknown schedule kind. Agents list every kind through MCP `schedule.list`
    /// ([Self::list_tasks]). Drop the filter once the routine screens support the kinds.
    pub fn list_app_tasks(&self, project_id: Option<&str>) -> Result<Vec<TaskView>, ScheduleError> {
        let mut tasks = self.list_tasks(project_id)?;
        tasks.retain(|task| !task.schedule.is_mcp_event() && !task.schedule.is_thread_event());
        Ok(tasks)
    }

    /// Fetch the full persisted `TaskRecord` by ID.
    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        store.get_task(id)
    }

    /// Fetch a public `TaskView` by ID.
    pub fn get_task_view(&self, id: &str) -> Result<Option<TaskView>, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        store
            .get_task(id)?
            .map(|record| self.view_of(&store, &record))
            .transpose()
    }

    /// Partially update an existing scheduled task, preserving omitted fields.
    pub fn update_task(&self, req: UpdateTaskRequest) -> Result<TaskView, ScheduleError> {
        self.update_task_checked(req, |_, _| Ok(()))
    }

    /// Partially update an existing scheduled task under the store lock, running `check` against
    /// the locked existing record before validating and storing the merged record.
    pub fn update_task_checked(
        &self,
        mut req: UpdateTaskRequest,
        check: impl FnOnce(&TaskRecord, &mut UpdateTaskRequest) -> Result<(), ScheduleError>,
    ) -> Result<TaskView, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let now_ms = self.now_ms();
        let new_secret = match &req.webhook_secret {
            Some(Some(raw)) => Some(raw.clone()),
            _ => None,
        };
        let (view, syncs_webhook) = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let existing = store.get_task(&req.id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{}' not found", req.id))
            })?;
            let was_webhook = existing.schedule.is_webhook();

            check(&existing, &mut req)?;
            // Read after the check: it may adjust the request.
            let routing_change = req.webhook_routing.clone();
            let routing_patch = req.webhook_routing_patch.clone();
            let is_outside = req.is_outside;
            let overrun_policy = req.overrun_policy;
            let existing_routing = store.webhook_routing(&existing.id)?;
            let updated = updated_task_record(existing, req, now_ms)?;
            let routing = match (routing_change, routing_patch) {
                (Some(change), _) => change,
                // Applied to the routing as stored now, under the same lock as the write.
                (None, Some(patch)) => patch.apply(existing_routing),
                // A schedule that stops being a webhook drops its routing.
                (None, None) if !updated.schedule.is_webhook() => None,
                (None, None) => existing_routing,
            };
            // Re-validated on every write: unbinding a `post` task is refused.
            let routing = check_routing(&updated, routing)?;
            if overrun_policy.is_some() && !updated.schedule.is_periodic() {
                return Err(ScheduleError::InvalidRequest(
                    "overrunPolicy applies only to periodic (interval or fixed_time) schedules"
                        .to_owned(),
                ));
            }
            if is_outside == Some(true) {
                store.set_outside_origin(&updated.id, true)?;
            }
            store.write_task_with_routing(&updated, false, Some(routing.as_ref()))?;
            if let Some(policy) = overrun_policy {
                store.set_overrun_policy(&updated.id, policy, now_ms)?;
            }
            // A script that stays may still be somebody else's.
            if is_outside == Some(false) && updated.gate_script.is_none() {
                store.set_outside_origin(&updated.id, false)?;
            }
            let syncs_webhook = was_webhook || updated.schedule.is_webhook();
            (self.view_of(&store, &updated)?, syncs_webhook)
        };

        self.poke();
        if syncs_webhook {
            self.sync_webhook_endpoints(
                std::slice::from_ref(&view.scheduled_task_id),
                new_secret.as_deref(),
            )?;
        }
        self.thread_event_opt_in(view.enabled && view.schedule.is_thread_event());
        Ok(view)
    }

    /// Give a webhook routine a new URL token; the gateway drops the old one at once.
    pub fn rotate_webhook_token(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<TaskView, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let task = self.owned_webhook_task(id, caller_project_id)?;
        let token = goat2_host_kit::util::new_token();
        let now_ms = self.now_ms();
        if !self
            .store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .set_webhook_token(&task.id, &token, now_ms)?
        {
            return Err(ScheduleError::NotFound(format!(
                "scheduled task '{id}' not found"
            )));
        }
        self.sync_webhook_endpoints(std::slice::from_ref(&task.id), None)?;
        self.get_task_view(&task.id)?
            .ok_or_else(|| ScheduleError::NotFound(format!("scheduled task '{id}' not found")))
    }

    /// A webhook task the caller may act on.
    fn owned_webhook_task(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<TaskRecord, ScheduleError> {
        let task = self
            .get_task(id)?
            .ok_or_else(|| ScheduleError::NotFound(format!("scheduled task '{id}' not found")))?;
        task.check_caller(caller_project_id)?;
        if !task.schedule.is_webhook() {
            return Err(ScheduleError::InvalidRequest(format!(
                "scheduled task '{id}' is not a webhook routine"
            )));
        }
        Ok(task)
    }

    /// Queue an owner-made request for a webhook routine through the same intake as a real one:
    /// a test (`body`, default `{}`) or a replay of a stored delivery (`replay_of`). The sender's
    /// credential check is skipped; filters, capture mode and dispatch apply. Returns the new
    /// delivery id.
    pub fn send_owner_webhook(
        &self,
        id: &str,
        body: Option<String>,
        replay_of: Option<&str>,
        caller_project_id: Option<&str>,
    ) -> Result<String, ScheduleError> {
        let task = self.owned_webhook_task(id, caller_project_id)?;
        super::starts::check_started(&task, self.now_ms())?;
        let Some(sync) = self.webhook_sync.get() else {
            return Err(ScheduleError::Internal(
                "webhook intake is not running on this host".to_owned(),
            ));
        };
        let pending = match replay_of {
            Some(original) => {
                let record = self
                    .store
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get_delivery(&task.id, original)?
                    .ok_or_else(|| {
                        ScheduleError::NotFound(format!("webhook delivery '{original}' not found"))
                    })?;
                let Some(request) = record.request else {
                    return Err(ScheduleError::InvalidRequest(
                        "this delivery has no stored request to replay".to_owned(),
                    ));
                };
                if request.body_truncated {
                    return Err(ScheduleError::InvalidRequest(
                        "this delivery's body was not stored whole (over 64 KiB or not UTF-8), so it cannot be replayed".to_owned(),
                    ));
                }
                let mut headers = request.headers;
                headers.insert("x-goat-replay-of".to_owned(), original.to_owned());
                PendingWebhook {
                    delivery_id: format!(
                        "{}{}",
                        super::OWNER_REPLAY_PREFIX,
                        uuid::Uuid::new_v4().simple()
                    ),
                    webhook_id: task.id.clone(),
                    body: request.body.into_bytes(),
                    headers,
                    path: format!("/v1/hooks/{}", task.id),
                    query: request.query,
                    received_at_ms: u64::try_from(self.now_ms()).unwrap_or(0),
                }
            }
            None => super::owner_test_webhook(&task.id, body, self.now_ms()),
        };
        sync.enqueue(&pending).map_err(ScheduleError::Internal)?;
        Ok(pending.delivery_id)
    }

    /// One recorded delivery of a task with its stored request.
    pub fn get_delivery(
        &self,
        task_id: &str,
        delivery_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<WebhookDeliveryView, ScheduleError> {
        let task = self.owned_webhook_task(task_id, caller_project_id)?;
        self.store
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_delivery(&task.id, delivery_id)?
            .map(|record| record.to_view())
            .ok_or_else(|| {
                ScheduleError::NotFound(format!("webhook delivery '{delivery_id}' not found"))
            })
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
            task.check_caller(caller_project_id)?;
            task.timing = timing;
            if task.enabled && !task.schedule.is_event_triggered() {
                task.next_run_at_ms = compute_next_run_for(
                    &task.id,
                    &task.schedule,
                    &task.timing,
                    task.starts_at_ms,
                    now_ms,
                );
            }
            task.updated_at_ms = now_ms;
            store.update_task(&task)?;
            self.view_of(&store, &task)?
        };
        self.poke();
        Ok(updated)
    }

    /// Pause all currently enabled scheduled tasks bound to `thread_id`.
    /// Returns the IDs of tasks transitioned from enabled to disabled so a later restore
    /// re-enables only those tasks (leaving manually disabled tasks off).
    pub fn pause_tasks_for_thread(&self, thread_id: &str) -> Result<Vec<String>, ScheduleError> {
        let _writes = self.webhook_write_guard();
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
            self.sync_webhook_endpoints_logged(&paused);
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
        let _writes = self.webhook_write_guard();
        let now_ms = self.now_ms();
        let (resumed, opted_in) = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let mut resumed = Vec::new();
            let mut opted_in = false;
            for id in task_ids {
                let Some(mut task) = store.get_task(id)? else {
                    continue;
                };
                if task.bound_thread_id.as_deref() != Some(expected_thread_id) {
                    continue;
                }
                // One past its end stays off; the others come back.
                if task.enabled || task.expired_at(now_ms) {
                    continue;
                }
                task.enabled = true;
                task.next_run_at_ms = if task.schedule.is_event_triggered() {
                    None
                } else {
                    compute_next_run_for(
                        &task.id,
                        &task.schedule,
                        &task.timing,
                        task.starts_at_ms,
                        now_ms,
                    )
                };
                task.updated_at_ms = now_ms;
                store.update_task(&task)?;
                opted_in |= task.schedule.is_thread_event();
                resumed.push(task.id);
            }
            (resumed, opted_in)
        };
        if !resumed.is_empty() {
            self.poke();
            self.sync_webhook_endpoints_logged(&resumed);
        }
        self.thread_event_opt_in(opted_in);
        Ok(resumed)
    }

    /// Permanently delete all scheduled tasks bound to `thread_id`.
    pub fn delete_tasks_for_thread(&self, thread_id: &str) -> Result<usize, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let (deleted, webhook_ids) = {
            let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
            let webhook_ids: Vec<String> = store
                .list_tasks_by_bound_thread(thread_id)?
                .into_iter()
                .filter(|task| task.schedule.is_webhook())
                .map(|task| task.id)
                .collect();
            (store.delete_tasks_by_bound_thread(thread_id)?, webhook_ids)
        };
        if deleted > 0 {
            self.poke();
            self.sync_webhook_endpoints_logged(&webhook_ids);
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
        existing.check_caller(caller_project_id)?;
        let rows = store.list_deliveries(task_id, DEFAULT_DELIVERIES_LIMIT)?;
        Ok(rows.iter().map(WebhookDeliveryRecord::to_view).collect())
    }

    /// Record a webhook delivery for a task (used by tests and webhook ingress).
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
            request: None,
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

    /// Load and validate a non-webhook task for manual execution (`run_now`).
    pub fn load_manual_task(
        &self,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<TaskRecord, ScheduleError> {
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        let task = store.get_task(task_id)?.ok_or_else(|| {
            ScheduleError::NotFound(format!("scheduled task '{task_id}' not found"))
        })?;
        task.check_caller(caller_project_id)?;
        if task.expired_at(self.now_ms()) {
            return Err(ScheduleError::InvalidRequest(
                super::expiry::EXPIRED.to_owned(),
            ));
        }
        if task.schedule.is_webhook() {
            return Err(ScheduleError::InvalidRequest(
                "webhook-triggered scheduled tasks cannot be run manually".to_owned(),
            ));
        }
        if task.schedule.is_app_event() {
            return Err(ScheduleError::InvalidRequest(
                "app event routines cannot be run manually; send a test event instead".to_owned(),
            ));
        }
        Ok(task)
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
