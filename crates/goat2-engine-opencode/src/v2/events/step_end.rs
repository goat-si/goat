//! How the last model step of an OpenCode 2 turn ended.

use goat2_engine_api::TurnOutcome;
use serde_json::Value;

use super::{Projection, TextKind, data_str, js_text};
use crate::common::step_end::{StepFailure, error_names_schema_failure};

/// The newest step's message, and why it failed.
#[derive(Default)]
pub(super) struct StepEnd {
    message: String,
    failure: Option<StepFailure>,
}

impl StepEnd {
    /// Output of `message` arrived: a step that ended in another message is no longer the last.
    pub(super) fn active(&mut self, message: &str) {
        if self.message != message {
            self.message = message.to_owned();
            self.failure = None;
        }
    }

    /// `session.step.ended` or `session.step.failed`. OpenCode retries after the latter, or fails
    /// the execution itself, so only a named schema failure is kept from it.
    pub(super) fn ended(&mut self, kind: &str, data: &Value) {
        self.message = js_text(data.get("assistantMessageID"));
        self.failure = if kind == "session.step.failed" {
            data.get("error")
                .is_some_and(error_names_schema_failure)
                .then_some(StepFailure::Schema)
        } else {
            StepFailure::of(data_str(data, "finish"), data_str(data, "rawFinish"))
        };
    }
}

impl Projection {
    /// An execution of this turn began: what an earlier one ended with no longer counts.
    pub(in crate::v2) fn begin_run(&mut self) {
        self.step = StepEnd::default();
    }

    /// History read after a reconnect, newest first: its newest answer decides.
    pub(in crate::v2) fn recover_step(&mut self, history: &[Value]) {
        let Some(message) = history
            .iter()
            .find(|message| data_str(message, "type") == Some("assistant"))
        else {
            return;
        };
        self.step
            .active(data_str(message, "id").unwrap_or_default());
        if let Some(finish) = data_str(message, "finish") {
            self.step.failure = StepFailure::of(Some(finish), data_str(message, "rawFinish"));
        }
    }

    /// The message of a schema failure. `worked` says that the turn finished a tool.
    pub(in crate::v2) fn schema_message(&self, worked: bool) -> String {
        StepFailure::Schema.message(self.has_progress(worked))
    }

    /// Whether the last step named a schema failure (the execution's own error may not).
    pub(in crate::v2) fn step_named_schema_failure(&self) -> bool {
        self.step.failure == Some(StepFailure::Schema)
    }

    /// Whether the turn already showed text or used a tool: sending it again could repeat work.
    fn has_progress(&self, worked: bool) -> bool {
        worked
            || self
                .texts
                .values()
                .any(|state| state.kind == TextKind::Text && !state.text.trim().is_empty())
    }

    /// The outcome with the last step's end taken into account, and the failure to report. Called
    /// once, when nothing else can still change the turn.
    pub(in crate::v2) fn settle_step_end(
        &mut self,
        outcome: TurnOutcome,
        worked: bool,
    ) -> (TurnOutcome, Option<StepFailure>) {
        match self.step.failure {
            Some(failure) if outcome == TurnOutcome::Done => {
                let reason = failure.message(self.has_progress(worked));
                (TurnOutcome::Failed { reason }, Some(failure))
            }
            _ => (outcome, None),
        }
    }
}
