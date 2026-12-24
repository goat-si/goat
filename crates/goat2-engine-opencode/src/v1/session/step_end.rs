//! How the last model step of an OpenCode 1 turn ended, and the sign of life in an empty reasoning
//! delta.

use goat2_contracts::ContentStreamKind;
use goat2_engine_api::TurnOutcome;
use serde_json::Value;

use super::{
    Inner,
    state::{Turn, text, truthy},
};
use crate::common::step_end::StepFailure;

/// One step's start or end.
#[derive(Debug, Clone)]
pub(super) struct StepEnd {
    message: String,
    order: u64,
    failure: Option<StepFailure>,
}

impl Turn {
    /// A `step-start` or `step-finish` part. A repeated part keeps its place.
    pub(super) fn record_step(&mut self, id: &str, message: &str, part: &Value) {
        if self.step_ends.contains_key(id) {
            return;
        }
        let failure = (text(part, "type") == Some("step-finish"))
            .then(|| StepFailure::of(text(part, "reason"), text(part, "rawFinish")))
            .flatten();
        let order = self.step_ends.len() as u64;
        self.step_ends.insert(
            id.to_owned(),
            StepEnd {
                message: message.to_owned(),
                order,
                failure,
            },
        );
    }

    /// A compaction moved past every step so far.
    pub(super) fn void_step_ends(&mut self) {
        for step in self.step_ends.values_mut() {
            step.failure = None;
        }
    }

    /// Why the last step this turn owns failed, and its message.
    fn failed_step(&self) -> Option<(StepFailure, &str)> {
        let step = self
            .step_ends
            .values()
            .filter(|step| self.usage_owners.get(&step.message) == Some(&true))
            .max_by_key(|step| step.order)?;
        Some((step.failure?, &step.message))
    }

    /// Whether part of the answer in `message` is already shown.
    fn shows_text_of(&self, message: &str) -> bool {
        self.roles.get(message).map(String::as_str) == Some("assistant")
            && self.parts.values().any(|part| {
                text(part, "type") == Some("text")
                    && text(part, "messageID") == Some(message)
                    && !truthy(part.get("ignored"))
                    && !truthy(part.get("synthetic"))
                    && text(part, "text").is_some_and(|body| !body.trim().is_empty())
            })
    }
}

impl Inner {
    /// The outcome with the last step's end taken into account. Called once, when nothing else can
    /// still change the turn.
    pub(super) fn settle_step_end(&self, turn: &Turn, outcome: TurnOutcome) -> TurnOutcome {
        if outcome != TurnOutcome::Done {
            return outcome;
        }
        let Some((failure, message)) = turn.failed_step() else {
            return outcome;
        };
        let reason = failure.message(turn.shows_text_of(message));
        self.step_failure_item(turn, failure, &reason);
        TurnOutcome::Failed { reason }
    }

    /// A `session.error` that names the schema failure: reports it and returns its message.
    pub(super) fn schema_failure(&self, turn: &Turn) -> String {
        let newest = turn
            .parts
            .values()
            .last()
            .and_then(|part| text(part, "messageID"));
        let message =
            StepFailure::Schema.message(newest.is_some_and(|message| turn.shows_text_of(message)));
        self.step_failure_item(turn, StepFailure::Schema, &message);
        message
    }

    fn step_failure_item(&self, turn: &Turn, failure: StepFailure, message: &str) {
        let id = format!("{}:error", turn.id);
        let now = self.sink.now();
        let value = failure.item(&self.base(&id, &turn.id, &now), message);
        self.completed(&turn.id, &turn.emitted, &id, value);
    }

    /// An empty reasoning delta says nothing, but it shows the model is still thinking. Only a real
    /// delta event comes here, never a stored part that is read again.
    pub(super) fn empty_reasoning_delta(&self, turn: &Turn, part: &Value) {
        let (Some(id), Some(message)) = (text(part, "id"), text(part, "messageID")) else {
            return;
        };
        if text(part, "type") == Some("reasoning")
            && turn.roles.get(message).map(String::as_str) == Some("assistant")
        {
            self.sink
                .content_delta(&turn.id, id, ContentStreamKind::ReasoningText, "");
        }
    }
}
