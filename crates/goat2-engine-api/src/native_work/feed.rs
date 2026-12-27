//! When one thread's list of running work is sent, and what a stop is fenced on.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{EngineDriver, LiveWorkItem, RunId, ThreadLiveWork};
use tokio::time::Instant;

/// The shortest time between two sends of one thread's live work.
pub const LIVE_WORK_EVERY: Duration = Duration::from_millis(250);

/// Orders the lists of every thread. Never reused while the host runs.
static REVISIONS: AtomicU64 = AtomicU64::new(1);

/// Reported ends kept for whoever waits for one.
const ENDED_KEPT: usize = 64;

/// What a stop is fenced on.
#[derive(Debug, Clone)]
pub struct NativeTask {
    pub run_id: Option<RunId>,
    pub driver: EngineDriver,
}

/// Where a task of a thread is.
#[derive(Debug, Clone)]
pub enum NativeTaskState {
    Running(NativeTask),
    /// The engine reported its end, or its session is gone.
    Ended,
    /// Never heard of, or no longer shown without a reported end.
    Unknown,
}

/// What to do with a list that may not have been sent.
#[derive(Debug)]
pub enum NextSend {
    /// Nothing, or a timer already looks after it.
    Nothing,
    /// Ask again after this time, as the thread's one timer.
    Wait(Duration),
    /// Send it now.
    Now(Arc<ThreadLiveWork>),
}

/// One thread's newest list and what is still to send of it.
#[derive(Debug, Default)]
pub struct NativeWorkFeed {
    latest: Option<Arc<ThreadLiveWork>>,
    sent_at: Option<Instant>,
    /// `latest` was not sent yet.
    unsent: bool,
    /// A timer looks at `unsent` later.
    timer: bool,
    /// Every running task by its id, also the ones a frame leaves out.
    tasks: HashMap<String, NativeTask>,
    /// The newest tasks that ended and do not run again.
    ended: VecDeque<String>,
}

impl NativeWorkFeed {
    /// The newest list, when anything runs.
    pub fn running(&self) -> Option<&Arc<ThreadLiveWork>> {
        self.latest.as_ref().filter(|work| !work.items.is_empty())
    }

    /// Something runs, or was not sent yet.
    pub fn is_hot(&self) -> bool {
        self.unsent || self.running().is_some()
    }

    pub fn task(&self, task_id: &str) -> NativeTaskState {
        match self.tasks.get(task_id) {
            Some(task) => NativeTaskState::Running(task.clone()),
            None if self.ended.iter().any(|ended| ended == task_id) => NativeTaskState::Ended,
            None => NativeTaskState::Unknown,
        }
    }

    /// `items` is all native work that runs now. `ended` names tasks the engine reported the end of
    /// since the last call.
    pub fn set(&mut self, items: Vec<LiveWorkItem>, ended: Vec<String>) {
        let task = |item: &LiveWorkItem| NativeTask {
            run_id: item.run_id.clone(),
            driver: item.driver.clone(),
        };
        self.tasks = items
            .iter()
            .map(|item| (item.task_id.clone(), task(item)))
            .collect();
        self.ended.extend(ended);
        self.ended.retain(|id| !self.tasks.contains_key(id));
        let extra = self.ended.len().saturating_sub(ENDED_KEPT);
        self.ended.drain(..extra);
        let revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
        self.latest = Some(Arc::new(ThreadLiveWork::bounded(revision, items)));
        self.unsent = true;
    }

    /// The next step for the unsent list. An empty list never waits.
    pub fn next_send(&mut self, from_timer: bool) -> NextSend {
        if from_timer {
            self.timer = false;
        }
        let Some(latest) = self.latest.clone().filter(|_| self.unsent) else {
            return NextSend::Nothing;
        };
        if let Some(wait) = self.wait() {
            // Another call may have started a timer already.
            return match std::mem::replace(&mut self.timer, true) {
                true => NextSend::Nothing,
                false => NextSend::Wait(wait),
            };
        }
        self.unsent = false;
        self.sent_at = Some(Instant::now());
        NextSend::Now(latest)
    }

    fn wait(&self) -> Option<Duration> {
        self.running()?;
        let since = self.sent_at?.elapsed();
        LIVE_WORK_EVERY
            .checked_sub(since)
            .filter(|wait| !wait.is_zero())
    }
}
