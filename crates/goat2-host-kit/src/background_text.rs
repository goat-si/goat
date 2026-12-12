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

/// What lines just published did to a thread's suggestion.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Observed {
    /// A shown suggestion went away (subscribers hear a clear).
    pub cleared: bool,
    /// The lines ended with this run completing: a suggestion may follow it.
    pub completed: Option<RunId>,
}

/// What [SuggestionBook::store] did with an offer.
#[derive(Debug, PartialEq, Eq)]
pub enum Stored {
    /// The run is no longer the one a suggestion may follow.
    Refused,
    /// The same suggestion is already shown.
    Same,
    /// Stored; subscribers hear it.
    New(PromptSuggestion),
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

    /// Applies a thread's newly published events in order.
    pub fn observe<'a>(
        &self,
        id: &ThreadId,
        events: impl IntoIterator<Item = &'a LogEvent>,
    ) -> Observed {
        let mut seen = Observed::default();
        for event in events {
            let eligible = match event {
                LogEvent::InputAccepted(_)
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
            seen.cleared |= self.reset(id, eligible.clone());
            seen.completed = eligible;
        }
        seen
    }

    /// Drops the thread's suggestion and aborts its fallback; `eligible` names the run a new one may
    /// follow. True when a shown suggestion went away.
    pub fn reset(&self, id: &ThreadId, eligible: Option<RunId>) -> bool {
        let mut threads = self.threads();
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

    /// Resets every thread (the setting was switched off); the threads whose shown suggestion went.
    pub fn clear_all(&self) -> Vec<ThreadId> {
        let ids: Vec<ThreadId> = self.threads().keys().cloned().collect();
        ids.into_iter().filter(|id| self.reset(id, None)).collect()
    }

    /// Stores `suggestion` while its run is still the one a suggestion may follow.
    pub fn store(&self, id: &ThreadId, suggestion: PromptSuggestion, native: bool) -> Stored {
        let mut threads = self.threads();
        let Some(entry) = threads
            .get_mut(id)
            .filter(|e| e.eligible.as_ref() == Some(&suggestion.source_run_id))
        else {
            return Stored::Refused;
        };
        if entry.shown.as_ref() == Some(&suggestion) {
            return Stored::Same;
        }
        entry.native |= native;
        entry.shown = Some(suggestion.clone());
        Stored::New(suggestion)
    }

    /// Whether a native suggestion is shown for `run` (the fallback then stays out).
    pub fn native_stored(&self, id: &ThreadId, run: &RunId) -> bool {
        self.threads()
            .get(id)
            .is_some_and(|e| e.native && e.shown.is_some() && e.eligible.as_ref() == Some(run))
    }

    /// Keeps the thread's fallback job so anything newer aborts it; a thread already reset aborts it.
    pub fn attach(&self, id: &ThreadId, job: AbortHandle) {
        match self.threads().get_mut(id) {
            Some(entry) => entry.job = Some(job),
            None => job.abort(),
        }
    }

    /// The fallback's host-wide slot: one background call at a time.
    pub fn slot(&self) -> Arc<Semaphore> {
        Arc::clone(&self.slot)
    }
}

#[cfg(test)]
#[path = "background_text_tests.rs"]
mod tests;
