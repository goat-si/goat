//! Secret scrubbing of the events Pi emits, by the redactor every SDK driver uses.

use goat2_engine_api::EngineEvent;

use super::Translator;

impl Translator {
    pub(super) fn apply_redaction(&mut self, events: Vec<EngineEvent>) -> Vec<EngineEvent> {
        events
            .into_iter()
            .flat_map(|event| self.redactor.apply(event))
            .collect()
    }
}
