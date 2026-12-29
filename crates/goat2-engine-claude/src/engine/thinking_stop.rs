//! Ends a turn whose model sends nothing but empty thinking blocks.
//!
//! Claude Code keeps such a turn open for as long as the model goes on, so the driver ends the process:
//! the turn fails with the reason, and the next message resumes the session.

use super::*;

/// What the active turn's thinking blocks show.
#[derive(Debug, Default)]
pub(super) struct ThinkingWatch {
    pub(super) guard: goat2_engine_api::EmptyThinkingGuard,
    /// The index of the open thinking block.
    open: Option<u64>,
    /// The limit was reached.
    looping: bool,
    /// Why the driver ended the turn, once it did.
    pub(super) stopped: Option<String>,
}

impl ThinkingWatch {
    pub(super) fn block_started(&mut self, index: Option<u64>, kind: &str) {
        if kind == "thinking" {
            self.open = index;
        } else if kind.ends_with("tool_use") {
            self.guard.tool_started();
        }
    }

    pub(super) fn block_stopped(&mut self, index: Option<u64>) {
        if self.open.is_some() && self.open == index {
            self.open = None;
            self.looping |= self.guard.thinking_finished();
        }
    }
}

impl Inner {
    /// Fails a turn that reached the limit. True when the caller has to end the process.
    pub(super) fn stop_empty_thinking(&self, state: &mut State) -> bool {
        let Some(turn) = state.turn.as_mut().filter(|turn| {
            turn.thinking.looping && turn.thinking.stopped.is_none() && !turn.interrupted
        }) else {
            return false;
        };
        let turn_id = turn.id.clone();
        let failure = goat2_engine_api::empty_thinking_failure("Claude");
        let reason = failure.message.clone();
        turn.thinking.stopped = Some(reason.clone());
        tracing::warn!(thread = %self.thread_id, "Claude sent only empty thinking; ending the turn");
        self.note_failure(state, &turn_id, "empty-thinking", failure);
        self.begin_close(state, reason);
        true
    }

    /// Shows why a turn failed as an error row of the turn.
    pub(super) fn note_failure(
        &self,
        state: &mut State,
        turn_id: &str,
        what: &str,
        failure: goat2_contracts::ProviderFailure,
    ) {
        let id = format!("{turn_id}:{what}");
        let body = TurnItemBody::Error {
            failure,
            retry: None,
        };
        let item = self.item(state, turn_id, &id, None, TurnItemStatus::Failed, body);
        self.complete(state, turn_id, item, None);
    }
}
