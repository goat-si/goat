//! The webhook consumer: takes deliveries out of the durable gateway outbox and runs them, several
//! tasks at once and one delivery of a task at a time.
//!
//! The outbox is the only record of what is left to do. A pass reads it, gives each idle task at most
//! one piece of work, and the next pass reads it again; a crash at any point repeats a step that the
//! delivery log or [super::webhook_ledger] recognises.

use std::collections::{HashMap, HashSet};

use tokio::sync::Notify;
use tokio::task::JoinSet;

use super::webhook::Intake;
use super::webhook_dedupe::{Gate, overdue};
use super::webhook_ledger::{DEFAULT_RETRY_WINDOW_MS, Ledger, Miss, Retry, Window};
use super::*;

use crate::gateway::store::{
    GatewayStore, GatewayStoreError, MAX_PENDING_WEBHOOKS, PendingWebhook,
};

/// Deliveries worked on at once, across all tasks.
const MAX_CONCURRENT: usize = 8;
/// Outbox rows read per pass, unless they all belong to tasks that cannot start any.
const PAGE: usize = 64;
/// Shortest time between passes that read past [PAGE] (they read request bodies).
const DEEP_READ_INTERVAL: Duration = Duration::from_millis(200);
/// Safety tick: a pass runs at least this often without a wake.
const FALLBACK_TICK: Duration = Duration::from_secs(1);
const SWEEP_INTERVAL_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_ERROR_CHARS: usize = 200;
/// Idle tasks whose state stays in memory.
const MAX_IDLE_LEDGERS: usize = 256;

/// One piece of work for one task.
#[derive(Debug)]
enum Work {
    Deliver(PendingWebhook),
    /// A window closed: run its holder with the newest request (None: it is the holder's).
    Fire {
        key: String,
        holder: Box<PendingWebhook>,
        latest: Option<Box<PendingWebhook>>,
    },
    /// The delivery failed too often or for too long.
    GiveUp {
        key: Option<String>,
        delivery: PendingWebhook,
        latest: Option<String>,
    },
    /// Remove an outbox row a later event of its burst replaced.
    Drop(String),
    /// Forget a window whose outbox rows are gone.
    Forget(String),
}

impl Work {
    /// The delivery whose failures count against this work.
    fn subject(&self) -> &str {
        match self {
            Self::Deliver(delivery) | Self::GiveUp { delivery, .. } => &delivery.delivery_id,
            Self::Fire { holder, .. } => &holder.delivery_id,
            Self::Drop(id) | Self::Forget(id) => id,
        }
    }

    /// Since when it could have run.
    fn due_at_ms(&self, ledger: &Ledger) -> Option<i64> {
        match self {
            Self::Deliver(delivery) => i64::try_from(delivery.received_at_ms).ok(),
            Self::Fire { key, .. } => ledger.windows().get(key).map(|window| window.due_at_ms),
            _ => None,
        }
    }
}

#[derive(Debug)]
enum Plan {
    Now(Work),
    /// Nothing before this time.
    At(i64),
    Idle,
}

/// The next work of a task from its outbox rows (oldest first). horizon is the arrival time up to
/// which the rows are known to be complete.
///
/// Work goes by event time: a window fires before a delivery that arrived after it closed, and not
/// before every delivery that arrived earlier had the chance to join.
fn plan(rows: &[&PendingWebhook], ledger: &Ledger, horizon: i64, now: i64) -> Plan {
    let find = |id: &str| rows.iter().copied().find(|row| row.delivery_id == id);
    let received = |row: &PendingWebhook| i64::try_from(row.received_at_ms).unwrap_or(i64::MAX);
    let gate = |id: &str, work: &dyn Fn(Option<&Retry>) -> Work| match ledger.retry(id) {
        Some(retry) if retry.next_at_ms > now => Plan::At(retry.next_at_ms),
        retry => Plan::Now(work(retry.filter(|retry| retry.exhausted(now)))),
    };
    if let Some(row) = rows.iter().find(|row| ledger.superseded(&row.delivery_id)) {
        return gate(&row.delivery_id, &|_| Work::Drop(row.delivery_id.clone()));
    }
    let mut next: Option<(&String, &Window, &PendingWebhook)> = None;
    for (key, window) in ledger.windows() {
        let Some(holder) = find(&window.holder) else {
            // The holder is done or moved to another Hub. Without it the window cannot run; its newest
            // event, if still here, starts over as a delivery of its own.
            if horizon >= window.last_at_ms
                && (find(&window.latest).is_some() || window.due_at_ms + DAY_MS < now)
            {
                return gate(key, &|_| Work::Forget(key.clone()));
            }
            continue;
        };
        if next.is_none_or(|(_, first, _)| window.due_at_ms < first.due_at_ms) {
            next = Some((key, window, holder));
        }
    }
    let head = rows
        .iter()
        .copied()
        .find(|row| !ledger.holds(&row.delivery_id));
    if let Some((key, window, holder)) = next
        && head.is_none_or(|head| window.due_at_ms <= received(head))
    {
        if !window.is_due(now) {
            return Plan::At(window.due_at_ms);
        }
        if horizon < window.due_at_ms.min(now) {
            return Plan::Idle;
        }
        let latest = find(&window.latest).filter(|row| row.delivery_id != window.holder);
        return gate(&window.holder, &|exhausted| match exhausted {
            Some(_) => Work::GiveUp {
                key: Some(key.clone()),
                delivery: holder.clone(),
                latest: latest.map(|row| row.delivery_id.clone()),
            },
            None => Work::Fire {
                key: key.clone(),
                holder: Box::new(holder.clone()),
                latest: latest.cloned().map(Box::new),
            },
        });
    }
    match head {
        None => Plan::Idle,
        Some(head) => gate(&head.delivery_id, &|exhausted| match exhausted {
            Some(_) => Work::GiveUp {
                key: None,
                delivery: head.clone(),
                latest: None,
            },
            None => Work::Deliver(head.clone()),
        }),
    }
}

fn outbox_error(what: &str, err: GatewayStoreError) -> ScheduleError {
    ScheduleError::Internal(format!("webhook outbox {what} failed ({})", err.kind()))
}

/// Everything one worker needs.
#[derive(Clone)]
struct Worker {
    runner: Runner,
    host: Host,
    gateway: Arc<GatewayStore>,
}

impl Worker {
    fn complete(&self, id: &str) -> Result<(), ScheduleError> {
        self.gateway
            .complete_webhook(id)
            .map_err(|err| outbox_error("completion", err))
    }

    /// Takes the row for this host before its first side effect. A batch read before an Auto-Hub
    /// transfer fence can not start a delivery the transfer is about to export (B-02); a started
    /// one keeps retrying here.
    fn claim(&self, id: &str) -> Result<bool, ScheduleError> {
        self.gateway
            .claim_webhook(id)
            .map_err(|err| outbox_error("claim", err))
    }

    /// Removes a row nothing runs for, unless a transfer took it.
    fn remove(&self, id: &str) -> Result<(), ScheduleError> {
        if self.claim(id)? {
            self.complete(id)?;
        }
        Ok(())
    }

    fn verified(&self, id: &str) -> Result<bool, ScheduleError> {
        self.gateway
            .delivery_signature_verified(id)
            .map_err(|err| outbox_error("signature read", err))
    }

    async fn perform(&self, ledger: &mut Ledger, work: &Work) -> Result<(), ScheduleError> {
        match work {
            Work::Drop(id) => self.remove(id),
            Work::Forget(key) => ledger.close_window(key),
            Work::Deliver(delivery) => self.deliver(ledger, delivery).await,
            Work::Fire {
                key,
                holder,
                latest,
            } => self.fire(ledger, key, holder, latest.as_deref()).await,
            Work::GiveUp {
                key,
                delivery,
                latest,
            } => {
                if !self.claim(&delivery.delivery_id)? {
                    return Ok(());
                }
                let reason = ledger
                    .retry(&delivery.delivery_id)
                    .map(|retry| retry.reason(self.runner.now_ms()))
                    .unwrap_or_default();
                let verified = self.verified(&delivery.delivery_id).unwrap_or(false);
                tracing::warn!(task_id = %delivery.webhook_id, delivery_id = %delivery.delivery_id, %reason, "webhook delivery given up");
                self.runner
                    .refuse_webhook(&self.host, delivery, verified, &reason)?;
                self.settle(ledger, key.as_deref(), delivery, latest.as_deref())
            }
        }
    }

    async fn deliver(
        &self,
        ledger: &mut Ledger,
        delivery: &PendingWebhook,
    ) -> Result<(), ScheduleError> {
        let id = &delivery.delivery_id;
        let verified = self.verified(id)?;
        let claim = || self.claim(id);
        match self
            .runner
            .gate_webhook(ledger, delivery, verified, &claim)?
        {
            Gate::Held | Gate::Moved | Gate::Joined { replaced: None } => return Ok(()),
            Gate::Joined {
                replaced: Some(replaced),
            } => {
                // The next pass drops a row that stays behind.
                if let Err(err) = self.remove(&replaced) {
                    tracing::warn!(%err, "replaced webhook event kept in the outbox for now");
                }
                return Ok(());
            }
            Gate::Settled => return self.settle(ledger, None, delivery, None),
            Gate::Overdue(reason) => {
                if self.claim(id)? {
                    self.runner
                        .refuse_webhook(&self.host, delivery, verified, &reason)?;
                    self.settle(ledger, None, delivery, None)?;
                }
                return Ok(());
            }
            Gate::Run => {}
        }
        if !self.claim(id)? {
            return Ok(());
        }
        let intake = Intake {
            signature_verified: verified,
            burst: None,
        };
        self.runner
            .admit_webhook(&self.host, delivery, &intake)
            .await?;
        self.settle(ledger, None, delivery, None)
    }

    async fn fire(
        &self,
        ledger: &mut Ledger,
        key: &str,
        holder: &PendingWebhook,
        latest: Option<&PendingWebhook>,
    ) -> Result<(), ScheduleError> {
        let Some(window) = ledger.windows().get(key).cloned() else {
            return Ok(());
        };
        let id = &holder.delivery_id;
        if !self.claim(id)? {
            return Ok(());
        }
        // A transfer that came after an earlier attempt claimed the holder keeps the newest event: it
        // runs on the other Hub, and this run uses the holder's own request.
        let latest = match latest {
            Some(row) if self.claim(&row.delivery_id)? => Some(row),
            _ => None,
        };
        let verified = self.verified(id)?;
        let latest_id = latest.map(|row| row.delivery_id.as_str());
        let limit = self.runner.max_delivery_age(&holder.webhook_id)?;
        if let Some(reason) = overdue(limit, window.due_at_ms, self.runner.now_ms()) {
            self.runner
                .refuse_webhook(&self.host, holder, verified, &reason)?;
            return self.settle(ledger, Some(key), holder, latest_id);
        }
        // The holder's identity with the newest request.
        let request = latest.unwrap_or(holder);
        let combined = PendingWebhook {
            delivery_id: id.clone(),
            received_at_ms: holder.received_at_ms,
            ..request.clone()
        };
        let intake = Intake {
            signature_verified: verified,
            burst: (window.count > 1).then_some(&window),
        };
        self.runner
            .admit_webhook(&self.host, &combined, &intake)
            .await?;
        // The run's log row carries the holder's own signature flag.
        if verified
            && let Some(latest) = latest_id
            && !self.verified(latest)?
        {
            self.runner.note_unsigned_request(holder, latest)?;
        }
        self.settle(ledger, Some(key), holder, latest_id)
    }

    /// Clears what a delivery with a recorded outcome leaves behind. The outbox row of the delivery
    /// goes last but the window, so an interrupted run of this repeats it.
    fn settle(
        &self,
        ledger: &mut Ledger,
        key: Option<&str>,
        delivery: &PendingWebhook,
        latest: Option<&str>,
    ) -> Result<(), ScheduleError> {
        let id = &delivery.delivery_id;
        if self.runner.webhook_start_failed(&delivery.webhook_id, id)? {
            ledger.release(id)?;
        }
        if let Some(latest) = latest {
            self.complete(latest)?;
        }
        self.complete(id)?;
        if let Some(key) = key {
            ledger.close_window(key)?;
        }
        Ok(())
    }

    async fn work(self, task_id: String, mut ledger: Ledger, work: Work) -> (String, Ledger) {
        match self.perform(&mut ledger, &work).await {
            Ok(()) => ledger.clear_retry(work.subject()),
            // An error of a stopping host says nothing about the delivery.
            Err(_) if self.host.is_shutting_down() => {}
            Err(err) => {
                tracing::warn!(%task_id, delivery_id = %work.subject(), %err, "webhook delivery deferred");
                let limit = match self.runner.max_delivery_age(&task_id) {
                    Ok(Some(minutes)) => i64::from(minutes) * 60_000,
                    _ => DEFAULT_RETRY_WINDOW_MS,
                };
                let now = self.runner.now_ms();
                let miss = match &err {
                    ScheduleError::Conflict(_) => Miss::Busy,
                    ScheduleError::Held(_) => Miss::Held {
                        since_ms: work.due_at_ms(&ledger).unwrap_or(now),
                    },
                    _ => Miss::Failed,
                };
                let error = goat2_secret_redaction::redact_text(&err.to_string());
                let error = clamp_chars(&error, MAX_ERROR_CHARS);
                ledger.note_failure(work.subject(), &error, miss, limit, now);
            }
        }
        (task_id, ledger)
    }
}

struct Consumer {
    worker: Worker,
    /// State of the tasks no worker has right now.
    idle: HashMap<String, Ledger>,
    running: JoinSet<(String, Ledger)>,
    /// Task and delivery of each running worker.
    busy: HashMap<tokio::task::Id, (String, String)>,
    last_deep_read: Option<tokio::time::Instant>,
    swept_at_ms: i64,
}

impl Consumer {
    fn data_dir(&self) -> &std::path::Path {
        &self.worker.host.options().data_dir
    }

    fn ledger(&mut self, task_id: &str) -> Ledger {
        match self.idle.remove(task_id) {
            Some(ledger) if ledger.is_unreadable() => ledger.reload(self.data_dir(), task_id),
            Some(ledger) => ledger,
            None => Ledger::load(self.data_dir(), task_id),
        }
    }

    /// Starts work for idle tasks while workers are free. Returns the time until something is due.
    fn start_work(&mut self, tick: Duration) -> Duration {
        let now = self.worker.runner.now_ms();
        let mut limit = PAGE;
        let mut wait = tick;
        while self.running.len() < MAX_CONCURRENT {
            let rows = match self.worker.gateway.pending_webhooks(limit) {
                Ok(rows) => rows,
                Err(err) => {
                    tracing::warn!(kind = err.kind(), "webhook outbox read failed");
                    return wait;
                }
            };
            let whole = rows.len() < limit || limit >= MAX_PENDING_WEBHOOKS as usize;
            if let Some(due) = self.start_from(&rows, whole, now) {
                let due =
                    Duration::from_millis(u64::try_from(due.saturating_sub(now)).unwrap_or(0));
                wait = wait.min(due.max(Duration::from_millis(1)));
            }
            if whole {
                break;
            }
            // Every row read belongs to a task that waits: look further for one that does not.
            if limit == PAGE {
                if let Some(ago) = self.last_deep_read.map(|at| at.elapsed())
                    && ago < DEEP_READ_INTERVAL
                {
                    return wait.min(DEEP_READ_INTERVAL - ago);
                }
                self.last_deep_read = Some(tokio::time::Instant::now());
            }
            limit = (limit * 4).min(MAX_PENDING_WEBHOOKS as usize);
        }
        wait
    }

    /// One pass over rows. Returns the earliest time a waiting task has something to do.
    fn start_from(&mut self, rows: &[PendingWebhook], whole: bool, now: i64) -> Option<i64> {
        let horizon = match rows.last() {
            Some(last) if !whole => i64::try_from(last.received_at_ms).unwrap_or(i64::MAX),
            _ => i64::MAX,
        };
        let busy: HashSet<&str> = self.busy.values().map(|(task, _)| task.as_str()).collect();
        let mut order: Vec<&str> = Vec::new();
        let mut by_task: HashMap<&str, Vec<&PendingWebhook>> = HashMap::new();
        for row in rows {
            let task = row.webhook_id.as_str();
            if busy.contains(task) {
                continue;
            }
            by_task
                .entry(task)
                .or_insert_with(|| {
                    order.push(task);
                    Vec::new()
                })
                .push(row);
        }
        let mut earliest: Option<i64> = None;
        for task in order {
            if self.running.len() >= MAX_CONCURRENT {
                break;
            }
            let ledger = self.ledger(task);
            match plan(&by_task[task], &ledger, horizon, now) {
                Plan::Now(work) => {
                    let subject = work.subject().to_owned();
                    let worker = self.worker.clone();
                    let handle = self
                        .running
                        .spawn(worker.work(task.to_owned(), ledger, work));
                    self.busy.insert(handle.id(), (task.to_owned(), subject));
                }
                Plan::At(at) => {
                    earliest = Some(earliest.map_or(at, |first| first.min(at)));
                    self.idle.insert(task.to_owned(), ledger);
                }
                Plan::Idle => {
                    self.idle.insert(task.to_owned(), ledger);
                }
            }
        }
        earliest
    }

    fn finished(
        &mut self,
        result: Result<(tokio::task::Id, (String, Ledger)), tokio::task::JoinError>,
    ) {
        match result {
            Ok((id, (task, ledger))) => {
                self.busy.remove(&id);
                self.idle.insert(task, ledger);
            }
            Err(err) => {
                // A panic takes the worker's state with it; what is on disk is what counts.
                if let Some((task, delivery)) = self.busy.remove(&err.id()) {
                    tracing::error!(task_id = %task, delivery_id = %delivery, "webhook worker stopped unexpectedly");
                    let mut ledger = Ledger::load(self.data_dir(), &task);
                    ledger.note_failure(
                        &delivery,
                        "the delivery worker stopped unexpectedly",
                        Miss::Failed,
                        DEFAULT_RETRY_WINDOW_MS,
                        self.worker.runner.now_ms(),
                    );
                    self.idle.insert(task, ledger);
                }
            }
        }
        if self.idle.len() > MAX_IDLE_LEDGERS {
            self.idle.retain(|_, ledger| ledger.has_retries());
        }
    }

    /// Removes the state files of deleted tasks, once an hour.
    fn sweep(&mut self) {
        let now = self.worker.runner.now_ms();
        if now.saturating_sub(self.swept_at_ms) < SWEEP_INTERVAL_MS {
            return;
        }
        self.swept_at_ms = now;
        let tasks = self
            .worker
            .runner
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .list_tasks(None);
        // An unreadable task is not a deleted one.
        if let Ok(tasks) = tasks {
            Ledger::sweep(self.data_dir(), tasks.iter().map(|task| task.id.as_str()));
        }
    }

    async fn run(mut self, wake: Arc<Notify>, tick: Duration) {
        while !self.worker.host.is_shutting_down() {
            self.sweep();
            let wait = self.start_work(tick);
            tokio::select! {
                Some(result) = self.running.join_next_with_id() => self.finished(result),
                () = wake.notified() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }
}

impl Runner {
    /// Drain the durable gateway outbox. The host owns this task and restarts it on startup.
    pub fn start_webhook_consumer(&self, host: &Host, gateway: Arc<GatewayStore>) {
        // The gateway has no enqueue signal yet, so nothing wakes this early: a new delivery is found
        // by the tick, and the ones behind it start as soon as a worker is free.
        self.consume_webhooks(host, gateway, Arc::new(Notify::new()), FALLBACK_TICK);
    }

    /// [Self::start_webhook_consumer] with the signal that a delivery was queued, and the longest time
    /// between two looks at the outbox without one.
    pub(crate) fn consume_webhooks(
        &self,
        host: &Host,
        gateway: Arc<GatewayStore>,
        wake: Arc<Notify>,
        tick: Duration,
    ) {
        if self.app_event_catalog_source().is_none() {
            self.install_app_event_catalog(Arc::new(crate::app_events::HostAppEventCatalog::new(
                host,
            )));
        }
        if let Some(source) = self.app_event_catalog_source() {
            source.attach_gateway(Arc::clone(&gateway));
        }
        let consumer = Consumer {
            worker: Worker {
                runner: self.clone(),
                host: host.clone(),
                gateway,
            },
            idle: HashMap::new(),
            running: JoinSet::new(),
            busy: HashMap::new(),
            last_deep_read: None,
            swept_at_ms: i64::MIN,
        };
        let handle = tokio::spawn(consumer.run(wake, tick));
        host.track(&handle);
    }
}

#[cfg(test)]
mod tests {
    use super::super::webhook_ledger::BurstEvent;
    use super::*;

    fn row(id: &str, at: u64) -> PendingWebhook {
        PendingWebhook {
            delivery_id: id.into(),
            webhook_id: "t".into(),
            body: Vec::new(),
            headers: std::collections::BTreeMap::new(),
            path: String::new(),
            query: String::new(),
            received_at_ms: at,
        }
    }

    fn event(id: &str, at: i64) -> BurstEvent {
        BurstEvent {
            id: id.into(),
            received_at_ms: at,
            summary: String::new(),
        }
    }

    /// A window opened at 1000 for 10 s, joined by b, in a throw-away folder.
    fn burst(dir: &std::path::Path) -> Ledger {
        let mut ledger = Ledger::load(dir, "t");
        let window = Window::open(event("a", 1_000), 10_000);
        ledger.open_window("k", window).unwrap();
        ledger.join_window("k", event("b", 2_000)).unwrap();
        ledger
    }

    fn next(rows: &[PendingWebhook], ledger: &Ledger, horizon: i64, now: i64) -> String {
        match plan(&rows.iter().collect::<Vec<_>>(), ledger, horizon, now) {
            Plan::Now(Work::Deliver(d)) => format!("deliver {}", d.delivery_id),
            Plan::Now(Work::Fire { latest, .. }) => {
                format!(
                    "fire {}",
                    latest.map_or("holder".into(), |row| row.delivery_id)
                )
            }
            Plan::Now(Work::GiveUp { delivery, .. }) => format!("give up {}", delivery.delivery_id),
            Plan::Now(Work::Drop(id)) => format!("drop {id}"),
            Plan::Now(Work::Forget(key)) => format!("forget {key}"),
            Plan::At(at) => format!("at {at}"),
            Plan::Idle => "idle".into(),
        }
    }

    #[test]
    fn a_window_fires_after_every_earlier_arrival_and_before_every_later_one() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = burst(dir.path());
        let held = [row("a", 1_000), row("b", 2_000)];
        assert_eq!(next(&held, &ledger, i64::MAX, 5_000), "at 11000");
        assert_eq!(next(&held, &ledger, i64::MAX, 11_000), "fire b");
        let with = |at| [held[0].clone(), held[1].clone(), row("c", at)];
        assert_eq!(next(&with(10_999), &ledger, i64::MAX, 20_000), "deliver c");
        assert_eq!(next(&with(11_000), &ledger, i64::MAX, 20_000), "fire b");
        // The page ends inside the window: an unread row may still belong to it.
        assert_eq!(next(&held, &ledger, 2_000, 20_000), "idle");
        assert_eq!(next(&held, &ledger, i64::MAX, 0), "at 11000");
    }

    #[test]
    fn a_clock_set_back_far_fires_the_window_instead_of_holding_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        let start = 1_000_000_000;
        ledger
            .open_window("k", Window::open(event("a", start), 10_000))
            .unwrap();
        let rows = [row("a", 1_000_000_000)];
        assert_eq!(
            next(&rows, &ledger, i64::MAX, start - 600_000),
            "fire holder"
        );
    }

    #[test]
    fn a_window_without_its_holder_is_forgotten_and_a_replaced_row_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = burst(dir.path());
        assert_eq!(
            next(&[row("b", 2_000)], &ledger, i64::MAX, 3_000),
            "forget k"
        );
        ledger.join_window("k", event("c", 3_000)).unwrap();
        let rows = [row("a", 1_000), row("b", 2_000), row("c", 3_000)];
        assert_eq!(next(&rows, &ledger, i64::MAX, 20_000), "drop b");
    }

    #[test]
    fn a_failing_delivery_blocks_its_own_task_until_it_is_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        let rows = [row("a", 1), row("b", 2)];
        ledger.note_failure("a", "down", Miss::Failed, DEFAULT_RETRY_WINDOW_MS, 100);
        let at = ledger.retry("a").unwrap().next_at_ms;
        assert_eq!(next(&rows, &ledger, i64::MAX, 100), format!("at {at}"));
        assert_eq!(next(&rows, &ledger, i64::MAX, at), "deliver a");
        assert_eq!(
            next(&rows, &ledger, i64::MAX, 100 + DEFAULT_RETRY_WINDOW_MS),
            "give up a"
        );
        ledger.clear_retry("a");
        assert_eq!(next(&rows[1..], &ledger, i64::MAX, 100), "deliver b");
    }

    #[tokio::test]
    async fn a_row_fenced_for_a_transfer_after_it_was_read_is_left_alone() {
        use crate::webhook_durability_tests::{Rig, delivery, now_ms, schedule};
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::open(dir.path()).await;
        let task = rig.task("Run", schedule(Some(5), None, None), false);
        let worker = Worker {
            runner: Runner(Arc::clone(rig.host.scheduled_tasks())),
            host: rig.host.clone(),
            gateway: Arc::clone(&rig.gateway),
        };
        let stale = delivery(&task, "stale", "{}", now_ms() - 10 * 60_000);
        let fresh = delivery(&task, "fresh", "{}", now_ms());
        rig.enqueue(&stale);
        rig.enqueue(&fresh);
        let db = rusqlite::Connection::open(dir.path().join("gateway.sqlite")).unwrap();
        db.execute(
            "INSERT INTO webhook_transfer_fences (webhook_id, transfer_id, role, created_at_ms) VALUES (?1, 't', 'source', 0)",
            [&task],
        )
        .unwrap();
        let mut ledger = Ledger::load(dir.path(), &task);
        for row in [&stale, &fresh] {
            worker.deliver(&mut ledger, row).await.unwrap();
            worker.remove(&row.delivery_id).unwrap();
        }
        let left: i64 = db
            .query_row("SELECT count(*) FROM webhook_outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 2, "the transfer still finds both rows");
        assert!(rig.rows(&task).is_empty());
        rig.close().await;
    }

    #[tokio::test]
    async fn a_retried_burst_leaves_a_newest_event_the_transfer_took() {
        use crate::webhook_durability_tests::{Rig, coalesce, delivery, now_ms, schedule};
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::open(dir.path()).await;
        let task = rig.task(
            "Build {{body.sha}}",
            schedule(None, coalesce("{{body.pr}}"), None),
            false,
        );
        let worker = Worker {
            runner: Runner(Arc::clone(rig.host.scheduled_tasks())),
            host: rig.host.clone(),
            gateway: Arc::clone(&rig.gateway),
        };
        let holder = delivery(&task, "holder", r#"{"pr":1,"sha":"aaa"}"#, now_ms());
        let latest = delivery(&task, "latest", r#"{"pr":1,"sha":"bbb"}"#, now_ms() + 1);
        let mut ledger = Ledger::load(dir.path(), &task);
        for row in [&holder, &latest] {
            rig.enqueue(row);
            worker.deliver(&mut ledger, row).await.unwrap();
        }
        // An earlier attempt claimed the holder and failed; then the fence came.
        assert!(worker.claim("holder").unwrap());
        let db = rusqlite::Connection::open(dir.path().join("gateway.sqlite")).unwrap();
        db.execute(
            "INSERT INTO webhook_transfer_fences (webhook_id, transfer_id, role, created_at_ms) VALUES (?1, 't', 'source', 0)",
            [&task],
        )
        .unwrap();
        let key = ledger.windows().keys().next().unwrap().clone();
        worker
            .fire(&mut ledger, &key, &holder, Some(&latest))
            .await
            .unwrap();
        let left: String = db
            .query_row(
                "SELECT group_concat(delivery_id) FROM webhook_outbox",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, "latest");
        assert!(rig.prompt("holder").unwrap().starts_with("Build <"));
        assert!(
            !rig.prompt("holder")
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .contains("bbb")
        );
        rig.close().await;
    }
}
