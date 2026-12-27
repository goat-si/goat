//! `Shared`: a provider retry the agent reports, as [EngineEvent::ProviderRetry].

use goat2_contracts::{ProviderFailure, ProviderRetry};

use super::*;

impl Shared {
    /// Only for the running turn of the session this runtime serves; its text goes out redacted.
    pub(super) fn provider_retry(
        &self,
        session_id: &str,
        mut failure: ProviderFailure,
        mut retry: ProviderRetry,
    ) {
        if self.session_id.get().map(String::as_str) != Some(session_id) {
            return;
        }
        let turn_id = {
            let mut state = self.state();
            let Some(turn_id) = (state.turn.as_ref())
                .filter(|turn| !turn.interrupted)
                .map(|turn| turn.turn_id.clone())
            else {
                return;
            };
            if retry.attempt == 0 {
                let before = (state.provider_retry.as_ref()).filter(|(turn, _)| *turn == turn_id);
                retry.attempt = before.map_or(0, |(_, attempt)| *attempt).saturating_add(1);
            }
            state.provider_retry = Some((turn_id.clone(), retry.attempt));
            turn_id
        };
        let texts = [&mut failure.log, &mut failure.code];
        for text in texts.into_iter().flatten().chain([&mut failure.message]) {
            *text = self.tool_redaction.scrub_text(text);
        }
        emit(
            self,
            EngineEvent::ProviderRetry {
                turn_id,
                failure,
                retry,
            },
        );
    }
}
