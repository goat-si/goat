//! Background ticker loop and non-blocking Host dispatch runner for scheduled tasks.

mod dispatch;
mod resilience;
#[cfg(test)]
mod resilience_tests;
mod thread_defaults;
mod watch;
mod webhook;
mod webhook_consumer;
mod webhook_dedupe;
mod webhook_ledger;

pub(crate) use dispatch::WebhookFiring;
pub(crate) use thread_defaults::{HELD_RETRY_MS, resolve_gate_context};

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::limits::CARD_TITLE_MAX_CHARS;
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    BotRole, DeliveryOutcome, InputId, InputMode, InputSource, LogEvent, ModelSelection,
    NotificationSource, NotifyKind, ProjectId, RunId, RunOutcome, ThreadId, ThreadKind,
    ThreadStatus, UserNotified,
};
use tokio::sync::{broadcast, oneshot};

use crate::api::{CardUpdate, ThreadLive};
use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput};
use crate::core::commands::{DEFAULT_RUNTIME_MODE, NewThread, create_thread, engine_config};
use crate::quiet::{self, should_notify_for_run};
use crate::time::format_rfc3339_ms;
use crate::{
    LastRunRecord, RunSettlement, ScheduleError, ScheduleStore, StoredSchedule, TaskRecord,
    WebhookDeliveryRecord,
};
use goat2_host_ports::push::ring::{RoutineEnd, ring_for_routine};
use goat2_host_ports::scheduled_tasks::guards::{
    ActiveRunGuard, DispatchGuard, MAX_TICK_SLEEP, RunningGuard, ScheduleWakes, add_wake,
    next_tick_backoff,
};
pub(crate) use goat2_host_ports::scheduled_tasks::run_log::run_reply_and_notified;
use goat2_host_ports::scheduled_tasks::run_log::{WatchedFiring, check_already_settled};
use goat2_host_ports::scheduled_tasks::{
    RunNowOutcome, ScheduledTaskService, StoredNotificationPolicy,
};

/// Interval between periodic non-blocking SQLite vacuum + WAL checkpoint passes.
const STORE_MAINTENANCE_INTERVAL_MS: i64 = 5 * 60 * 1000;

/// Thin wrapper over `Arc<ScheduledTaskService>` that carries the `Host`-dispatching runner
/// methods in `goat2-host-scheduler` (L6).
#[derive(Clone)]
pub struct Runner(pub Arc<ScheduledTaskService>);

impl Deref for Runner {
    type Target = ScheduledTaskService;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Runner {
    #[cfg(test)]
    pub(crate) async fn dispatch_claimed_for_test(
        &self,
        host: &Host,
        claimed: TaskRecord,
    ) -> Result<RunNowOutcome, ScheduleError> {
        let guard = DispatchGuard::acquire(self.dispatching(), self.dispatch_done(), &claimed.id)
            .expect("no other dispatch of this task");
        self.dispatch_task_with_guard(host, claimed, self.now_ms(), None, guard, true)
            .await
    }

    #[cfg(test)]
    pub(crate) fn notify_auto_disabled_for_test(&self, host: &Host) -> usize {
        self.notify_auto_disabled_due(host)
    }

    #[cfg(test)]
    pub(crate) async fn fire_due_for_test(&self, host: &Host, now_ms: i64) -> usize {
        let claimed = self.claim_due(host, now_ms).await.expect("claim due tasks");
        let count = claimed.len();
        for task in claimed {
            let _ = self.dispatch_task(host, task, now_ms).await;
        }
        count
    }

    /// Cancels the deleted task's firings still waiting in a thread's queue, so a deleted schedule
    /// leaves no ghost wake.
    pub async fn purge_wakes(&self, host: &Host, task_id: &str, mut wakes: ScheduleWakes) {
        loop {
            let notified = self.dispatch_done().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if DispatchGuard::acquire(self.dispatching(), self.dispatch_done(), task_id).is_some()
                || host.is_shutting_down()
            {
                break;
            }
            notified.await;
        }
        for (firing, run) in self
            .active_runs()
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

    /// Trigger a non-webhook scheduled task immediately without waiting for the agent turn to finish.
    pub async fn run_now(
        &self,
        host: &Host,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<RunNowOutcome, ScheduleError> {
        self.load_manual_task(task_id, caller_project_id)?;

        loop {
            let notified = self.dispatch_done().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if host.is_shutting_down() {
                return Err(ScheduleError::Internal("host is shutting down".to_owned()));
            }

            let Some(guard) =
                DispatchGuard::acquire(self.dispatching(), self.dispatch_done(), task_id)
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

    fn find_pending_bound_firing(&self, host: &Host, task: &TaskRecord) -> Option<RunNowOutcome> {
        let bound_id = task.bound_thread_id.as_deref()?;
        let bound_tid = ThreadId::new(bound_id.to_owned());
        let card = host.store().card(&bound_tid)?;
        if crate::bot::registry::bot_of_thread(host, &bound_tid)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return None;
        }
        let fold = host.store().fold(&bound_tid)?;

        let existing_firing_id = {
            let active = self.active_runs().lock().unwrap_or_else(|p| p.into_inner());
            fold.queued_inputs.iter().find_map(|queued| {
                let prompt_matches = queued.text == task.prompt
                    || queued.text.strip_prefix(&task.prompt).is_some_and(|rest| {
                        rest.starts_with(resilience::PRIOR_FAILURE_NOTE_PREFIX)
                    });
                if !prompt_matches || fold.active_run_input_ids.contains(&queued.input_id) {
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
    pub fn start_background(&self, host: &Host) {
        if host.is_shutting_down() {
            return;
        }
        self.running().store(true, Ordering::SeqCst);
        let running_guard = RunningGuard(Arc::clone(self.running()));
        let runner = self.clone();
        let host_clone = host.clone();
        let handle = tokio::spawn(async move {
            let _running_guard = running_guard;
            Arc::new(runner).ticker_loop(host_clone).await;
        });
        host.track(&handle);
        self.start_app_events(host);
    }
}

#[cfg(test)]
#[allow(dead_code)] // reason: test extension helpers used across scheduler and gateway webhook tests
pub(crate) trait ServiceRunnerTestExt {
    fn runner(&self) -> Runner;
    fn start_background(&self, host: &Host) {
        self.runner().start_background(host);
    }
    fn start_webhook_consumer(
        &self,
        host: &Host,
        gateway: Arc<crate::gateway::store::GatewayStore>,
    ) {
        self.runner().start_webhook_consumer(host, gateway);
    }
    async fn run_now(
        &self,
        host: &Host,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<RunNowOutcome, ScheduleError> {
        self.runner()
            .run_now(host, task_id, caller_project_id)
            .await
    }
    async fn purge_wakes(&self, host: &Host, task_id: &str, wakes: ScheduleWakes) {
        self.runner().purge_wakes(host, task_id, wakes).await;
    }
    async fn fire_due_for_test(&self, host: &Host, now_ms: i64) -> usize {
        self.runner().fire_due_for_test(host, now_ms).await
    }
    fn notify_auto_disabled_for_test(&self, host: &Host) -> usize {
        self.runner().notify_auto_disabled_for_test(host)
    }
    async fn dispatch_claimed_for_test(
        &self,
        host: &Host,
        claimed: TaskRecord,
    ) -> Result<RunNowOutcome, ScheduleError> {
        self.runner().dispatch_claimed_for_test(host, claimed).await
    }
    async fn accept_webhook(
        &self,
        host: &Host,
        delivery: &crate::gateway::store::PendingWebhook,
    ) -> Result<(), ScheduleError> {
        self.runner().accept_webhook(host, delivery).await
    }
}

#[cfg(test)]
impl ServiceRunnerTestExt for Arc<ScheduledTaskService> {
    fn runner(&self) -> Runner {
        Runner(Arc::clone(self))
    }
}
