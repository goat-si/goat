//! Who started an agent's run, for the checks that let a run act beyond its own thread.
//!
//! Two checks ask it, each with its own policy: `thread.send` whether the run is interactive
//! ([is_person_started_run]) and the remote cross-thread check whether only a person drove it
//! ([is_person_driven_run]). Both used to read the thread's whole log on every call. They now share
//! one view per thread ([LogViews]) that keeps the events both policies match on and reads only the
//! lines written since the last call.
//!
//! The answer is the policy's answer on the whole log. A compaction drops the events of finished
//! runs, so the selector remembers which runs and inputs it dropped events of; a question about one
//! of them (an older run, a run started a second time, an input accepted a second time) is decided
//! from one whole read. A read error is returned and the callers refuse.
//!
//! As for the approval gates ([goat2_host_cua::gate_log]), a line damaged after the view read it no
//! longer refuses the answer, unless it is the view's last line. Damage before that does.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use goat2_contracts::{InputId, LogEvent, RunId, ThreadId};
use goat2_host_cua::gate_log::{LogViews, Selector, slim_input};
use goat2_host_store::{StoreResult, ThreadStore};

use super::cross_thread::{is_person_driven_run, is_person_started_run};

/// Dropped runs and inputs a view remembers. Of the views that dropped more only the newest is kept,
/// as of those that hold too many events, so memory stays bounded.
const MAX_DROPPED: usize = 16 * 1024;

/// Every accepted input (without its content), run start, steer and delivery.
#[derive(Default)]
pub struct RunOriginEvents {
    /// Hashes of the runs and inputs a compaction dropped events of. Two ids with one hash cost a
    /// whole read, never a wrong answer.
    dropped: HashSet<u64>,
}

fn run_key(run: &RunId) -> u64 {
    key(0, run.as_str())
}

fn input_key(input: &InputId) -> u64 {
    key(1, input.as_str())
}

fn key(kind: u8, id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    (kind, id).hash(&mut hasher);
    hasher.finish()
}

impl RunOriginEvents {
    /// Whether `events` hold everything the log says about `run` and the inputs it names.
    fn covers(&self, run: &RunId, events: &[&LogEvent]) -> bool {
        let kept = |input: &InputId| !self.dropped.contains(&input_key(input));
        self.dropped.is_empty()
            || (!self.dropped.contains(&run_key(run))
                && events.iter().all(|event| match event {
                    LogEvent::RunStarted(e) if e.run_id == *run => e.input_ids.iter().all(kept),
                    LogEvent::InputSteering(e) if e.run_id == *run => kept(&e.input_id),
                    LogEvent::InputDelivered(e) if e.run_id == *run => kept(&e.input_id),
                    _ => true,
                }))
    }
}

impl Selector for RunOriginEvents {
    /// The remote cross-thread check reads the log ahead and asks again under the capability fence.
    const KEEP_NEWEST_LARGE: bool = true;

    fn keep(&mut self, event: &LogEvent) -> Option<LogEvent> {
        match event {
            LogEvent::InputAccepted(input) => {
                let mut input = slim_input(input);
                input.request_hash = None;
                input.model_override = None;
                Some(LogEvent::InputAccepted(input))
            }
            LogEvent::RunStarted(started) => {
                let mut started = started.clone();
                started.engine_ref = None;
                Some(LogEvent::RunStarted(started))
            }
            LogEvent::InputSteering(_) | LogEvent::InputDelivered(_) => Some(event.clone()),
            _ => None,
        }
    }

    fn witnesses(&self, _: &ThreadId, _: &[LogEvent], retirable: &[bool]) -> Vec<bool> {
        retirable.iter().map(|retirable| !retirable).collect()
    }

    fn dropped(&mut self, event: &LogEvent) {
        self.dropped.insert(match event {
            LogEvent::InputAccepted(e) => input_key(&e.input_id),
            LogEvent::RunStarted(e) => run_key(&e.run_id),
            LogEvent::InputSteering(e) => run_key(&e.run_id),
            LogEvent::InputDelivered(e) => run_key(&e.run_id),
            _ => return,
        });
    }

    fn outgrown(&self) -> bool {
        self.dropped.len() > MAX_DROPPED
    }
}

/// The run origin views of this host's threads. The first call for a thread reads its whole log, so
/// call from a blocking thread (or inside `off_async_workers`), never directly on an async worker.
#[derive(Default)]
pub struct RunOrigins {
    views: LogViews<RunOriginEvents>,
}

impl RunOrigins {
    /// [is_person_started_run] over `thread`'s log.
    pub fn started_by_person(
        &self,
        store: &dyn ThreadStore,
        thread: &ThreadId,
        run: &RunId,
    ) -> StoreResult<bool> {
        self.decide(store, thread, run, |events| {
            is_person_started_run(events.iter().copied(), run)
        })
    }

    /// [is_person_driven_run] over `thread`'s log.
    pub fn driven_by_person(
        &self,
        store: &dyn ThreadStore,
        thread: &ThreadId,
        run: &RunId,
    ) -> StoreResult<bool> {
        self.decide(store, thread, run, |events| {
            is_person_driven_run(events.iter().copied(), run)
        })
    }

    fn decide(
        &self,
        store: &dyn ThreadStore,
        thread: &ThreadId,
        run: &RunId,
        policy: impl Fn(&[&LogEvent]) -> bool,
    ) -> StoreResult<bool> {
        self.views.with_events_or_whole(
            store,
            thread,
            |selector, events| selector.covers(run, events),
            policy,
        )
    }

    /// The views themselves, for tests that count their calls or wait for one to end.
    #[cfg(any(test, feature = "test-support"))]
    pub fn views(&self) -> &LogViews<RunOriginEvents> {
        &self.views
    }
}
