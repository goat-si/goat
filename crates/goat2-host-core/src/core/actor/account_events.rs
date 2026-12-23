//! Actor methods: what a session's events say about the provider account it runs on.

use super::*;

impl Actor {
    /// Hands an engine's account signal, and the proof that a completed turn gives, to the providers module,
    /// with the sign-in the session started on and the model it runs.
    pub(super) fn note_account_event(&self, event: &EngineEvent) {
        let (signal, started_ms) = match (event, &self.phase) {
            (EngineEvent::AccountSignal { signal }, _) => (Some(signal), 0),
            (
                EngineEvent::TurnFinished {
                    turn_id,
                    outcome: TurnOutcome::Done,
                },
                Phase::Running(run),
            ) if run.turn_id == *turn_id => (None, run.started_ms),
            _ => return,
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let model = match &self.phase {
            Phase::Running(run) => Some(run.settings.model_selection.model.clone()),
            _ => self
                .host
                .inner
                .store
                .card(&self.id)
                .map(|card| card.engine.model_selection.model),
        };
        let providers = &self.host.inner.providers;
        let (id, epoch) = (session.provider_instance_id.as_str(), session.usage_epoch);
        match signal {
            Some(signal) => {
                providers.record_account_signal(&self.host, id, epoch, model.as_deref(), signal);
            }
            None => {
                providers.record_account_worked(
                    &self.host,
                    id,
                    epoch,
                    model.as_deref(),
                    started_ms,
                );
            }
        }
    }
}
