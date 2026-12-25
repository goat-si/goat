//! Next-prompt suggestions on the host. State and pure filtering/prompting live in `goat2-host-kit`
//! (`background_text`, `prompt_suggestion`); this module owns timing, redaction and live frames.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{EngineDriver, PromptSuggestion, ProviderInteractionMode, RunId, ThreadId};
use goat2_host_kit::prompt_suggestion as pure;

use crate::core::Host;
use crate::core::handoff::redact_handoff_text;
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
        let events = appended.lines.iter().map(|line| &line.event);
        let completed = book.observe(id, events, || self.prompt_suggestion_update(id, None));
        if let Some(run) = completed
            && self.inner.settings.get().prompt_suggestions
            && !self.is_shutting_down()
        {
            let task = tokio::spawn(fallback(self.clone(), id.clone(), run.clone()));
            self.track(&task);
            book.attach(id, &run, task.abort_handle());
        }
    }

    /// Clears every shown suggestion (the setting was switched off).
    pub(crate) fn clear_prompt_suggestions(&self) {
        self.inner
            .text_jobs
            .suggestions
            .clear_all(|id| self.prompt_suggestion_update(id, None));
    }

    /// Offers a suggestion for `run` if the setting is on, `run` is still eligible, the thread is
    /// idle outside plan mode, and the text passes redaction and the silence filter.
    pub(crate) fn offer_prompt_suggestion(
        &self,
        id: &ThreadId,
        run: &RunId,
        text: &str,
        native: bool,
    ) -> bool {
        let values = self.inner.secrets.approval_values();
        let filtered = (redact_handoff_text(values.as_ref(), text) == text)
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
        let allowed = || self.inner.settings.get().prompt_suggestions;
        self.inner
            .text_jobs
            .suggestions
            .store(id, suggestion, native, allowed, |s| {
                self.prompt_suggestion_update(id, Some(s))
            })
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

/// The fallback for one completed run; re-checks eligibility at each step.
async fn fallback(host: Host, id: ThreadId, run: RunId) {
    let book = &host.inner.text_jobs.suggestions;
    let skip = |h: &Host| book.native_stored(&id, &run) || !h.prompt_suggestion_open(&id, &run);
    tokio::time::sleep(SETTLE).await;
    let is_claude = host
        .store()
        .card(&id)
        .and_then(|c| c.engine_ref)
        .is_some_and(|r| r.driver == EngineDriver::ClaudeAgent);
    if is_claude {
        tokio::time::sleep(NATIVE_GRACE).await;
    }
    let (Some(card), false) = (host.store().card(&id), skip(&host)) else {
        return;
    };
    let (store, thread, of) = (Arc::clone(host.store()), id.clone(), run.clone());
    let end = card.applied_seq + 1;
    let read = tokio::task::spawn_blocking(move || {
        pure::read_run_context(
            |b, n| store.read_page(&thread, b, n),
            |b| store.read_blob_bounded(&thread, b, pure::MAX_BLOB_READ_BYTES),
            end,
            &of,
        )
    });
    let Ok(Ok(Some(mut context))) = read.await else {
        return;
    };
    let values = host.inner.secrets.approval_values().clone();
    context.redact_with(|s| redact_handoff_text(values.as_ref(), s));
    let Ok(_slot) = book.slot().acquire_owned().await else {
        return;
    };
    if host.pressure().level == crate::pressure::Level::Critical || skip(&host) {
        return;
    }
    let model = crate::git_text::text_generation_route(&host.inner.providers, &host.inner.settings);
    if !model.is_some_and(|model| host.may_send_thread_to(&id, &model)) {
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
        && redact_handoff_text(values.as_ref(), text) == text
        && let Some(accepted) = pure::accept_for_context(text, &context)
    {
        host.offer_prompt_suggestion(&id, &run, &accepted, false);
    }
}

#[cfg(test)]
#[path = "prompt_suggestions_tests.rs"]
mod tests;
