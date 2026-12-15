//! The host's background text jobs (thread titles and next-prompt suggestions): their slots and the
//! next-prompt suggestion book. goat2-host-core owns the timing, the model calls and the frames
//! (`thread_actions/title.rs`, `prompt_suggestions.rs`); this is the state they share.
//!
//! The book keeps one suggestion per thread, live only. It follows the thread's last completed run
//! and goes with anything newer: an input, a run start, a question or approval, plan mode, archive,
//! or a run that did not complete.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_contracts::{
    LogEvent, PromptSuggestion, ProviderInteractionMode, RunId, RunOutcome, ThreadId,
};
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

/// The background text state of one host.
pub struct BackgroundText {
    /// One title generation at a time on this host (its own slot, never a run's start slot).
    pub title_jobs: Arc<Semaphore>,
    /// Threads with a title job running: a pending request whose job is gone (its completion
    /// could not be saved) is settled by the next request.
    pub title_running: Mutex<HashSet<ThreadId>>,
    pub suggestions: SuggestionBook,
}

impl Default for BackgroundText {
    fn default() -> Self {
        Self {
            title_jobs: Arc::new(Semaphore::new(1)),
            title_running: Mutex::new(HashSet::new()),
            suggestions: SuggestionBook::default(),
        }
    }
}

#[derive(Default)]
struct Entry {
    /// The completed run a suggestion may follow; None once anything newer happened.
    eligible: Option<RunId>,
    /// A native suggestion was stored for `eligible`, so the fallback stays out.
    native: bool,
    shown: Option<PromptSuggestion>,
    job: Option<AbortHandle>,
}

/// The next-prompt suggestions of a host's threads, with the fallback's own one-call slot.
pub struct SuggestionBook {
    threads: Mutex<HashMap<ThreadId, Entry>>,
    slot: Arc<Semaphore>,
}

impl Default for SuggestionBook {
    fn default() -> Self {
        Self {
            threads: Mutex::new(HashMap::new()),
            slot: Arc::new(Semaphore::new(1)),
        }
    }
}

impl SuggestionBook {
    fn threads(&self) -> MutexGuard<'_, HashMap<ThreadId, Entry>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The thread's shown suggestion.
    pub fn current(&self, id: &ThreadId) -> Option<PromptSuggestion> {
        self.threads().get(id)?.shown.clone()
    }

    /// The run a suggestion for the thread may follow.
    pub fn eligible(&self, id: &ThreadId) -> Option<RunId> {
        self.threads().get(id)?.eligible.clone()
    }

    /// Applies a thread's newly published events in order, calling `cleared` (under the book's lock,
    /// so a clear and a newer offer reach subscribers in the order the book saw them) whenever a
    /// shown suggestion goes. The run the events end with completing, when they do.
    pub fn observe<'a>(
        &self,
        id: &ThreadId,
        events: impl IntoIterator<Item = &'a LogEvent>,
        mut cleared: impl FnMut(),
    ) -> Option<RunId> {
        let mut threads = self.threads();
        let mut completed = None;
        for event in events {
            let eligible = match event {
                LogEvent::InputAccepted(_)
                | LogEvent::InputSteering(_)
                | LogEvent::RunStarted(_)
                | LogEvent::RequestOpened(_) => None,
                LogEvent::ThreadChanged(change)
                    if change.interaction_mode == Some(ProviderInteractionMode::Plan)
                        || change.archived_at.is_some() =>
                {
                    None
                }
                LogEvent::RunFinished(done) => {
                    (done.outcome == RunOutcome::Completed).then(|| done.run_id.clone())
                }
                _ => continue,
            };
            if reset(&mut threads, id, eligible.clone()) {
                cleared();
            }
            completed = eligible;
        }
        completed
    }

    /// Resets every thread (the setting was switched off), calling `cleared` under the book's lock
    /// for each thread whose shown suggestion went.
    pub fn clear_all(&self, mut cleared: impl FnMut(&ThreadId)) {
        let mut threads = self.threads();
        let ids: Vec<ThreadId> = threads.keys().cloned().collect();
        for id in ids {
            if reset(&mut threads, &id, None) {
                cleared(&id);
            }
        }
    }

    /// Stores `suggestion` while its run is still the one a suggestion may follow and `allowed` (the
    /// setting, read under the book's lock so switching off cannot pass it) says yes, and calls
    /// `publish` under the lock when it is new. A fallback never replaces a native one. False when
    /// refused.
    pub fn store(
        &self,
        id: &ThreadId,
        suggestion: PromptSuggestion,
        native: bool,
        allowed: impl FnOnce() -> bool,
        publish: impl FnOnce(PromptSuggestion),
    ) -> bool {
        let mut threads = self.threads();
        let Some(entry) = threads
            .get_mut(id)
            .filter(|e| e.eligible.as_ref() == Some(&suggestion.source_run_id))
        else {
            return false;
        };
        if (entry.native && !native) || !allowed() {
            return false;
        }
        if entry.shown.as_ref() != Some(&suggestion) {
            entry.native |= native;
            entry.shown = Some(suggestion.clone());
            publish(suggestion);
        }
        true
    }

    /// Whether a native suggestion is shown for `run` (the fallback then stays out).
    pub fn native_stored(&self, id: &ThreadId, run: &RunId) -> bool {
        self.threads()
            .get(id)
            .is_some_and(|e| e.native && e.shown.is_some() && e.eligible.as_ref() == Some(run))
    }

    /// Keeps the thread's fallback job for `run` so anything newer aborts it; a thread already
    /// reset or eligible for a different run aborts `job` immediately.
    pub fn attach(&self, id: &ThreadId, run: &RunId, job: AbortHandle) {
        let mut threads = self.threads();
        match threads
            .get_mut(id)
            .filter(|entry| entry.eligible.as_ref() == Some(run))
        {
            Some(entry) => {
                if let Some(previous) = entry.job.replace(job) {
                    previous.abort();
                }
            }
            None => job.abort(),
        }
    }

    /// The fallback's host-wide slot: one background call at a time.
    pub fn slot(&self) -> Arc<Semaphore> {
        Arc::clone(&self.slot)
    }
}

/// Drops the thread's suggestion and aborts its fallback; `eligible` names the run a new one may
/// follow. True when a shown suggestion went away.
fn reset(threads: &mut HashMap<ThreadId, Entry>, id: &ThreadId, eligible: Option<RunId>) -> bool {
    let entry = threads.entry(id.clone()).or_default();
    if let Some(job) = entry.job.take() {
        job.abort();
    }
    let cleared = entry.shown.take().is_some();
    entry.native = false;
    entry.eligible = eligible;
    if entry.eligible.is_none() {
        threads.remove(id);
    }
    cleared
}

#[cfg(test)]
#[path = "background_text_tests.rs"]
mod tests;
