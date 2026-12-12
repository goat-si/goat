//! Next-prompt suggestions on the host (the filter, prompt and context are pure, in
//! goat2-host-kit `prompt_suggestion`). One suggestion per thread, live only: it follows the
//! thread's last completed run and goes away with anything newer (an input, a run start, a
//! question or approval, plan mode, archive, a run that did not complete). Two sources:
//!
//! - native: a Claude session asked for `promptSuggestions` sends one after its turn
//!   ([Host::offer_prompt_suggestion] from the thread actor);
//! - fallback: after a completed run a person started, one background-model call with that run's
//!   message and answer, when no native suggestion was stored for it (its own host-wide slot, never
//!   a run or title slot; skipped under critical pressure; 5 s; any failure is silent).
//!
//! Every suggestion passes secret redaction and the silence filter before it is stored, and is
//! sent only to the person's own UI sockets (thread_feed), never to peers, cards or pushes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    LogEvent, PromptSuggestion, ProviderInteractionMode, RunId, RunOutcome, ThreadId,
};
use goat2_engine_api::TextGenerationRequest;
use goat2_host_kit::prompt_suggestion as pure;

use crate::core::Host;
use crate::store::Appended;

/// How long the host waits after a run completed before it asks the background model.
pub const SETTLE: Duration = Duration::from_millis(400);
/// Extra wait for a session that sends native suggestions, so its own one wins.
pub const NATIVE_GRACE: Duration = Duration::from_secs(4);
/// The fallback call's deadline.
pub const DEADLINE: Duration = Duration::from_secs(5);
/// Log lines read back to find the run's message and answer.
const CONTEXT_LINES: usize = 200;

#[derive(Default)]
struct Entry {
    /// The completed run a suggestion may follow; None once anything newer happened.
    eligible: Option<RunId>,
    /// A native suggestion was stored for `eligible`, so the fallback stays out.
    native: bool,
    shown: Option<PromptSuggestion>,
    job: Option<tokio::task::AbortHandle>,
}

/// The host's suggestion state: one entry per thread that has or may get a suggestion.
pub(crate) struct SuggestionState {
    threads: Mutex<HashMap<ThreadId, Entry>>,
    /// Fallback calls at once on this host.
    slot: Arc<tokio::sync::Semaphore>,
}

impl Default for SuggestionState {
    fn default() -> Self {
        Self {
            threads: Mutex::new(HashMap::new()),
            slot: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }
}

impl Host {
    /// The thread's current suggestion, for a subscriber that joins.
    pub fn prompt_suggestion(&self, id: &ThreadId) -> Option<PromptSuggestion> {
        let threads = self.inner.prompt_suggestions.threads.lock().ok()?;
        threads.get(id)?.shown.clone()
    }

    /// Clears or arms the thread's suggestion from lines just published (Host::publish_inner).
    pub(crate) fn prompt_suggestions_observed(&self, id: &ThreadId, appended: &Appended) {
        for line in &appended.lines {
            match &line.event {
                LogEvent::InputAccepted(_)
                | LogEvent::RunStarted(_)
                | LogEvent::RequestOpened(_) => {
                    self.reset_prompt_suggestion(id, None);
                }
                LogEvent::ThreadChanged(change)
                    if change.interaction_mode == Some(ProviderInteractionMode::Plan)
                        || change.archived_at.is_some() =>
                {
                    self.reset_prompt_suggestion(id, None);
                }
                LogEvent::RunFinished(done) => {
                    let completed = done.outcome == RunOutcome::Completed;
                    self.reset_prompt_suggestion(id, completed.then(|| done.run_id.clone()));
                    if completed && self.inner.settings.get().prompt_suggestions {
                        self.spawn_prompt_suggestion_fallback(id, done.run_id.clone());
                    }
                }
                _ => {}
            }
        }
    }

    /// Drops the thread's suggestion and fallback; `eligible` names the run a new one may follow.
    fn reset_prompt_suggestion(&self, id: &ThreadId, eligible: Option<RunId>) {
        let cleared = {
            let Ok(mut threads) = self.inner.prompt_suggestions.threads.lock() else {
                return;
            };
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
        };
        if cleared {
            self.publish_prompt_suggestion(id, None);
        }
    }

    /// Clears every shown suggestion (the setting was switched off).
    pub(crate) fn clear_prompt_suggestions(&self) {
        let ids: Vec<ThreadId> = match self.inner.prompt_suggestions.threads.lock() {
            Ok(threads) => threads.keys().cloned().collect(),
            Err(_) => return,
        };
        for id in ids {
            self.reset_prompt_suggestion(&id, None);
        }
    }

    /// Offers a suggestion for `run`. Stored and sent only while the setting is on, `run` is still
    /// the thread's last completed run with nothing after it, no run is active, nothing waits for
    /// the person, plan mode is off, and the text has no secret and passes the silence filter.
    pub(crate) fn offer_prompt_suggestion(
        &self,
        id: &ThreadId,
        run: &RunId,
        text: &str,
        native: bool,
    ) -> bool {
        if !self.inner.settings.get().prompt_suggestions || !self.prompt_suggestion_open(id, run) {
            return false;
        }
        if goat2_secret_redaction::redact_text(text) != text {
            return false;
        }
        let Some(text) = pure::accept(text).filter(|t| PromptSuggestion::text_fits(t)) else {
            return false;
        };
        let suggestion = PromptSuggestion {
            text,
            source_run_id: run.clone(),
            generated_at: crate::util::now_rfc3339(),
        };
        {
            let Ok(mut threads) = self.inner.prompt_suggestions.threads.lock() else {
                return false;
            };
            let Some(entry) = threads
                .get_mut(id)
                .filter(|e| e.eligible.as_ref() == Some(run))
            else {
                return false;
            };
            if entry.shown.as_ref() == Some(&suggestion) {
                return true;
            }
            entry.native |= native;
            entry.shown = Some(suggestion.clone());
        }
        self.publish_prompt_suggestion(id, Some(suggestion));
        true
    }

    /// Whether a suggestion may still follow `run` on this thread.
    fn prompt_suggestion_open(&self, id: &ThreadId, run: &RunId) -> bool {
        let eligible = self
            .inner
            .prompt_suggestions
            .threads
            .lock()
            .ok()
            .and_then(|threads| threads.get(id).and_then(|e| e.eligible.clone()));
        if eligible.as_ref() != Some(run) {
            return false;
        }
        let (Some(card), Some(fold)) = (self.store().card(id), self.store().fold(id)) else {
            return false;
        };
        fold.active_run_id.is_none()
            && fold.open_requests.is_empty()
            && fold.queued_inputs.is_empty()
            && card.archived_at.is_none()
            && card.engine.interaction_mode != Some(ProviderInteractionMode::Plan)
    }

    fn native_prompt_suggestion_stored(&self, id: &ThreadId, run: &RunId) -> bool {
        self.inner
            .prompt_suggestions
            .threads
            .lock()
            .is_ok_and(|threads| {
                threads.get(id).is_some_and(|e| {
                    e.native && e.shown.is_some() && e.eligible.as_ref() == Some(run)
                })
            })
    }

    fn publish_prompt_suggestion(&self, id: &ThreadId, suggestion: Option<PromptSuggestion>) {
        self.prompt_suggestion_update(id, suggestion);
    }

    fn spawn_prompt_suggestion_fallback(&self, id: &ThreadId, run: RunId) {
        // A host that is shutting down starts no background work that would keep it alive.
        if self.is_shutting_down() {
            return;
        }
        let task = tokio::spawn(fallback(self.clone(), id.clone(), run));
        self.track(&task);
        let Ok(mut threads) = self.inner.prompt_suggestions.threads.lock() else {
            task.abort();
            return;
        };
        match threads.get_mut(id) {
            Some(entry) => entry.job = Some(task.abort_handle()),
            None => task.abort(),
        }
    }
}

/// The fallback for one completed run. Every step re-checks that the run is still the thread's
/// last one; the task is aborted when anything newer arrives.
async fn fallback(host: Host, id: ThreadId, run: RunId) {
    tokio::time::sleep(SETTLE).await;
    let native_session = host
        .store()
        .card(&id)
        .and_then(|card| card.engine_ref)
        .is_some_and(|r| r.driver == goat2_contracts::EngineDriver::ClaudeAgent);
    if native_session {
        tokio::time::sleep(NATIVE_GRACE).await;
    }
    if host.native_prompt_suggestion_stored(&id, &run) || !host.prompt_suggestion_open(&id, &run) {
        return;
    }
    let Some(card) = host.store().card(&id) else {
        return;
    };
    let store = Arc::clone(host.store());
    let (thread, before) = (id.clone(), card.applied_seq + 1);
    let Ok(Ok((lines, _))) =
        tokio::task::spawn_blocking(move || store.read_page(&thread, before, CONTEXT_LINES)).await
    else {
        return;
    };
    let Some(mut context) = pure::run_context(&lines, &run) else {
        return;
    };
    // The background model is another provider than the thread's: nothing secret leaves.
    context.message = goat2_secret_redaction::redact_text(&context.message);
    context.answer = goat2_secret_redaction::redact_text(&context.answer);
    let Ok(_slot) = Arc::clone(&host.inner.prompt_suggestions.slot)
        .acquire_owned()
        .await
    else {
        return;
    };
    if host.pressure().level == crate::pressure::Level::Critical
        || host.native_prompt_suggestion_stored(&id, &run)
        || !host.prompt_suggestion_open(&id, &run)
    {
        return;
    }
    let Some(selection) =
        crate::git_text::text_generation_route(&host.inner.providers, &host.inner.settings)
    else {
        return;
    };
    let Ok((factory, target, _)) = host
        .inner
        .providers
        .factory_for_start(selection.instance_id.as_str())
    else {
        return;
    };
    let request = TextGenerationRequest {
        thread_id: Some(id.clone()),
        model: selection.model.clone(),
        reasoning_effort: crate::core::instructions::extract_reasoning_effort(
            selection.options.as_deref(),
        ),
        prompt: pure::build_prompt(&context),
        output_schema: pure::output_schema(),
        cwd: card.resolved_cwd().to_owned().into(),
        timeout: DEADLINE,
    };
    let answer = match tokio::time::timeout(DEADLINE, factory.generate_text(&target, request)).await
    {
        Ok(Ok(answer)) => answer,
        Ok(Err(e)) => {
            tracing::debug!(thread = %id, error = %e, "prompt suggestion: generation failed");
            return;
        }
        Err(_) => return,
    };
    if let Some(text) = pure::read_answer(&answer) {
        let text = goat2_secret_redaction::redact_text(text);
        host.offer_prompt_suggestion(&id, &run, &text, false);
    }
}

#[cfg(test)]
#[path = "prompt_suggestions_tests.rs"]
mod tests;
