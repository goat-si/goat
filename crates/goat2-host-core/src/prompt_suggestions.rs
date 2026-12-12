//! Next-prompt suggestions on the host. The book (goat2-host-kit `background_text`) keeps one
//! suggestion per thread, following its last completed run; the filter, prompt and run context are
//! pure (goat2-host-kit `prompt_suggestion`). Two sources: a Claude session asked for
//! `promptSuggestions` sends one after its turn (the actor calls [Host::offer_prompt_suggestion]);
//! otherwise one background-model call follows a completed run a person started (the book's own
//! one-call slot, skipped under critical pressure, 5 s, any failure silent). Every suggestion passes
//! secret redaction and the silence filter, and goes only to the person's own client sockets
//! (thread_feed), never to peers, cards or pushes.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{PromptSuggestion, ProviderInteractionMode, RunId, ThreadId};
use goat2_host_kit::background_text::Stored;
use goat2_host_kit::prompt_suggestion as pure;

use crate::core::Host;
use crate::forge::git_actions::text_generation::GitTextGenerator;

/// How long the host waits after a run completed before it asks the background model.
pub const SETTLE: Duration = Duration::from_millis(400);
/// Extra wait for a Claude session, so its own native suggestion wins.
pub const NATIVE_GRACE: Duration = Duration::from_secs(4);
/// The fallback call's deadline.
pub const DEADLINE: Duration = Duration::from_secs(5);

impl Host {
    /// The thread's current suggestion, for a subscriber that joins.
    pub fn prompt_suggestion(&self, id: &ThreadId) -> Option<PromptSuggestion> {
        self.inner.text_jobs.suggestions.current(id)
    }

    /// Clears or arms the thread's suggestion from lines just published (Host::publish_inner).
    pub(crate) fn prompt_suggestions_observed(
        &self,
        id: &ThreadId,
        appended: &crate::store::Appended,
    ) {
        let book = &self.inner.text_jobs.suggestions;
        let seen = book.observe(id, appended.lines.iter().map(|line| &line.event));
        if seen.cleared {
            self.prompt_suggestion_update(id, None);
        }
        // A host that is shutting down starts no background work that would keep it alive.
        if let Some(run) = seen.completed
            && self.inner.settings.get().prompt_suggestions
            && !self.is_shutting_down()
        {
            let task = tokio::spawn(fallback(self.clone(), id.clone(), run));
            self.track(&task);
            book.attach(id, task.abort_handle());
        }
    }

    /// Clears every shown suggestion (the setting was switched off).
    pub(crate) fn clear_prompt_suggestions(&self) {
        for id in self.inner.text_jobs.suggestions.clear_all() {
            self.prompt_suggestion_update(&id, None);
        }
    }

    /// Offers a suggestion for `run`: stored and sent only while the setting is on, `run` is still the
    /// thread's last completed run with nothing after it, no run is active, nothing waits for the
    /// person, plan mode is off, and the text has no secret and passes the silence filter.
    pub(crate) fn offer_prompt_suggestion(
        &self,
        id: &ThreadId,
        run: &RunId,
        text: &str,
        native: bool,
    ) -> bool {
        let filtered = (goat2_secret_redaction::redact_text(text) == text)
            .then(|| pure::accept(text))
            .flatten()
            .filter(|t| PromptSuggestion::text_fits(t));
        let (Some(text), true) = (filtered, self.prompt_suggestion_open(id, run)) else {
            return false;
        };
        let suggestion = PromptSuggestion {
            text,
            source_run_id: run.clone(),
            generated_at: crate::util::now_rfc3339(),
        };
        match self
            .inner
            .text_jobs
            .suggestions
            .store(id, suggestion, native)
        {
            Stored::New(suggestion) => self.prompt_suggestion_update(id, Some(suggestion)),
            Stored::Same => {}
            Stored::Refused => return false,
        }
        true
    }

    /// Whether a suggestion may still follow `run` on this thread.
    fn prompt_suggestion_open(&self, id: &ThreadId, run: &RunId) -> bool {
        let (Some(card), Some(fold)) = (self.store().card(id), self.store().fold(id)) else {
            return false;
        };
        self.inner.settings.get().prompt_suggestions
            && self.inner.text_jobs.suggestions.eligible(id).as_ref() == Some(run)
            && fold.active_run_id.is_none()
            && fold.open_requests.is_empty()
            && fold.queued_inputs.is_empty()
            && card.archived_at.is_none()
            && card.engine.interaction_mode != Some(ProviderInteractionMode::Plan)
    }
}

/// The fallback for one completed run. Every step re-checks that the run is still the thread's last
/// one and no native suggestion came; the book aborts the task when anything newer arrives.
async fn fallback(host: Host, id: ThreadId, run: RunId) {
    let book = &host.inner.text_jobs.suggestions;
    let skip =
        |host: &Host| book.native_stored(&id, &run) || !host.prompt_suggestion_open(&id, &run);
    tokio::time::sleep(SETTLE).await;
    let card = host.store().card(&id);
    let claude = card.as_ref().and_then(|c| c.engine_ref.as_ref());
    if claude.is_some_and(|r| r.driver == goat2_contracts::EngineDriver::ClaudeAgent) {
        tokio::time::sleep(NATIVE_GRACE).await;
    }
    let (Some(card), false) = (card, skip(&host)) else {
        return;
    };
    let (store, thread, before) = (Arc::clone(host.store()), id.clone(), card.applied_seq + 1);
    let read = tokio::task::spawn_blocking(move || store.read_page(&thread, before, 200)).await;
    let Some(mut context) = read
        .ok()
        .and_then(Result::ok)
        .and_then(|(lines, _)| pure::run_context(&lines, &run))
    else {
        return;
    };
    // The background model may be another provider than the thread's: nothing secret leaves.
    context.message = goat2_secret_redaction::redact_text(&context.message);
    context.answer = goat2_secret_redaction::redact_text(&context.answer);
    let Ok(_slot) = book.slot().acquire_owned().await else {
        return;
    };
    if host.pressure().level == crate::pressure::Level::Critical || skip(&host) {
        return;
    }
    let generator = crate::git_text::EngineGitTextGenerator::new(
        Arc::clone(&host.inner.providers),
        Arc::clone(&host.inner.settings),
    );
    let prompt = pure::build_prompt(&context);
    let call = generator.generate(card.resolved_cwd().as_ref(), &prompt, pure::output_schema());
    if let Ok(Ok(answer)) = tokio::time::timeout(DEADLINE, call).await
        && let Some(text) = pure::read_answer(&answer)
    {
        host.offer_prompt_suggestion(&id, &run, &goat2_secret_redaction::redact_text(text), false);
    }
}

#[cfg(test)]
#[path = "prompt_suggestions_tests.rs"]
mod tests;
