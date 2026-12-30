use std::sync::Arc;

use goat2_engine_api::TurnOutcome;
use serde_json::Value;

use super::super::Inner;
use super::super::settle::base;
use super::super::state::{State, Turn, data, event_id, kind};
use crate::common::billing_retry;
use crate::common::failures::{
    FailureCategory, FailureSignal, account_signal, extract_reset_at_from_text,
    extract_reset_at_from_value, failure_category, safe_failure,
};
use crate::common::items::{error_item, error_item_with_reset_at};
use crate::common::step_end::error_names_schema_failure;

impl Inner {
    /// An error item for a failed background execution a turn took over.
    fn prior_wake_failure(&self, turn_id: &str, event: &Value) {
        let native = event_id(event);
        let id = format!("{turn_id}:prior-wake:{native}");
        let now = self.now();
        let failure = error_item(
            &base(&id, &native, turn_id, &now),
            "OpenCode background execution failed",
            "provider_error",
        );
        self.sink
            .item_completed(turn_id, failure, Some((turn_id.to_owned(), id.clone())));
    }

    /// Classify an OpenCode 2 error/retry object without exposing raw provider text.
    fn classify_v2_error(error: &Value) -> (Option<FailureCategory>, String) {
        let nested_data = error.get("data").unwrap_or(&Value::Null);
        let text = [
            error.get("message"),
            error.get("response").and_then(|r| r.get("body")),
            nested_data.get("message"),
            nested_data.get("responseBody"),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
        let status = error
            .get("status")
            .or_else(|| error.get("statusCode"))
            .or_else(|| nested_data.get("statusCode"))
            .or_else(|| nested_data.get("status"))
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok());
        let name = error
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| nested_data.get("name").and_then(Value::as_str));
        let kind = error
            .get("type")
            .or_else(|| error.get("code"))
            .or_else(|| error.get("errorType"))
            .or_else(|| nested_data.get("type"))
            .or_else(|| nested_data.get("code"))
            .and_then(Value::as_str)
            .filter(|value| *value != "retry");
        let signal = FailureSignal {
            status,
            name,
            kind,
            text: (!text.is_empty()).then_some(text.as_str()),
        };
        let schema =
            error_names_schema_failure(error).then_some(FailureCategory::SchemaEnforcement);
        (schema.or_else(|| failure_category(&signal)), text)
    }

    /// Track usage-limit retries on an active OpenCode 2 turn and carry any explicit reset time.
    pub(super) fn record_v2_usage_limit_retry(
        &self,
        turn: &mut Turn,
        event: &Value,
        turn_id: &str,
    ) {
        let payload = data(event)
            .get("error")
            .filter(|v| v.is_object())
            .or_else(|| data(event).get("status").filter(|v| v.is_object()))
            .unwrap_or_else(|| data(event));
        // OpenCode decides after a failed step whether it retries at all.
        if kind(event) != "session.step.failed" {
            billing_retry::report(self.sink.as_ref(), turn_id, payload, data(event));
        }
        let (category, text) = Self::classify_v2_error(payload);
        if category == Some(FailureCategory::UsageLimit) {
            let parsed_reset =
                extract_reset_at_from_value(payload).or_else(|| extract_reset_at_from_text(&text));
            if let Some(reset_at) = parsed_reset {
                turn.usage_limit_reset_at = Some(reset_at);
            }
            let (message, _, _) = safe_failure("OpenCode", FailureCategory::UsageLimit);
            self.sink.usage_limited(
                Some(turn_id),
                &message,
                turn.usage_limit_reset_at.as_deref(),
            );
            if let Some(signal) =
                account_signal(category, payload, turn.usage_limit_reset_at.as_deref())
            {
                self.sink.account_signal(signal);
            }
        }
    }

    /// `session.ts:616-643`: the root execution ended.
    pub(super) fn route_terminal(self: &Arc<Self>, st: &mut State, event: &Value, turn_id: &str) {
        let kind = kind(event);
        let failed = kind == "session.execution.failed";
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if turn.prior_wake_terminals.remove(&event_id(event)) {
            if failed {
                self.prior_wake_failure(turn_id, event);
            }
            return;
        }
        if turn.taking_wake {
            turn.taking_wake = false;
            turn.running = false;
            if failed {
                self.prior_wake_failure(turn_id, event);
            }
            return;
        }
        turn.running = false;
        let mut outcome = if failed {
            TurnOutcome::Failed {
                reason: "OpenCode 2 turn failed".into(),
            }
        } else if kind == "session.execution.interrupted" || turn.interrupted {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::Done
        };
        if failed {
            // OpenCode's error text is classified only, never shown (failures.ts; v1 v2/adapter.ts:1814-1824).
            let error = data(event).get("error").cloned().unwrap_or(Value::Null);
            let (category, text) = Self::classify_v2_error(&error);
            let schema = turn.projection.step_named_schema_failure();
            if let Some(category) =
                category.or(schema.then_some(FailureCategory::SchemaEnforcement))
            {
                let (mut message, class, auth) = safe_failure("OpenCode", category);
                if category == FailureCategory::SchemaEnforcement {
                    message = (turn.projection).schema_message(!turn.completed_tools.is_empty());
                }
                if auth {
                    self.sink.auth_required(Some(turn_id), None, &message, None);
                }
                let reset_at = if category == FailureCategory::UsageLimit {
                    extract_reset_at_from_value(&error)
                        .or_else(|| extract_reset_at_from_text(&text))
                        .or_else(|| turn.usage_limit_reset_at.clone())
                } else {
                    None
                };
                if let Some(signal) = account_signal(Some(category), &error, reset_at.as_deref()) {
                    self.sink.account_signal(signal);
                }
                let native = event_id(event);
                let id = format!("{turn_id}:failure:{native}");
                let now = self.now();
                let failure = error_item_with_reset_at(
                    &base(&id, &native, turn_id, &now),
                    &message,
                    class,
                    reset_at.as_deref(),
                );
                self.sink
                    .item_completed(turn_id, failure, Some((turn_id.to_owned(), id.clone())));
                outcome = TurnOutcome::Failed { reason: message };
            }
        }
        if matches!(outcome, TurnOutcome::Failed { .. }) {
            self.finish(st, turn_id, outcome);
            return;
        }
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if !turn.steers.is_empty() || turn.awaiting_start {
            turn.held = Some(outcome);
            self.schedule_settlement(st, turn_id);
            return;
        }
        self.finish(st, turn_id, outcome);
    }
}
