//! `schedule.*` MCP input for the event triggers (B-15): `mcp_event` and `thread_event` kinds,
//! filters and validation. A child of [super] (split out to keep `schedule.rs` under the file-size
//! ratchet); everything public is re-exported there.

use serde::{Deserialize, Serialize};

use super::{ScheduleTriggerInput, WebhookFilterInput};

/// `schedule.eventKind`: an MCP event kind for `mcp_event`, a thread event kind for `thread_event`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EventKindInput {
    Mcp(crate::scheduled_tasks::StoredMcpEventKind),
    Thread(crate::scheduled_tasks::StoredThreadEventKind),
}

/// Optional narrowing of an `mcp_event` trigger. Every set field must match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpEventFilterInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Vec<WebhookFilterInput>>,
}

fn mcp_event_fields_set(trigger: &ScheduleTriggerInput) -> bool {
    trigger.server.is_some()
        || trigger.event_kind.is_some()
        || trigger.filter.as_ref().is_some_and(Option::is_some)
}

pub(super) fn reject_mcp_event_fields(trigger: &ScheduleTriggerInput) -> Result<(), String> {
    if mcp_event_fields_set(trigger) {
        Err(
            "schedule.server, schedule.eventKind, and schedule.filter are only valid for mcp_event schedules"
                .into(),
        )
    } else {
        Ok(())
    }
}

fn validate_mcp_event_filter(filter: &McpEventFilterInput) -> Result<(), String> {
    let stored = crate::scheduled_tasks::StoredMcpEventFilter {
        method: filter.method.clone(),
        uri_prefix: filter.uri_prefix.clone(),
        payload: filter.payload.as_ref().map(|list| {
            list.iter()
                .map(crate::core::mcp_ops::convert_webhook_filter)
                .collect()
        }),
    };
    stored
        .validate_and_normalize()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

pub(super) fn validate_mcp_event_trigger(trigger: &ScheduleTriggerInput) -> Result<(), String> {
    if trigger.every_ms.is_some()
        || trigger.time_of_day.is_some()
        || trigger.weekdays.as_ref().is_some_and(Option::is_some)
    {
        return Err(
            "schedule.everyMs, timeOfDay, and weekdays are not valid for mcp_event schedules"
                .into(),
        );
    }
    if trigger.sets_webhook_options() || trigger.capture_mode.as_ref().is_some_and(Option::is_some)
    {
        return Err("webhook options are only valid for webhook schedules".into());
    }
    let Some(server) = trigger.server.as_deref() else {
        return Err("schedule.server is required when schedule.type is \"mcp_event\"".into());
    };
    if !crate::scheduled_tasks::is_valid_mcp_event_server_name(server.trim()) {
        return Err(format!(
            "schedule.server must be 1-{} bytes of ASCII letters, digits, '.', '_', '-' or ':' (no '..')",
            crate::scheduled_tasks::MAX_MCP_EVENT_SERVER_BYTES
        ));
    }
    if !matches!(trigger.event_kind, Some(EventKindInput::Mcp(_))) {
        return Err(
            "schedule.eventKind is required and must be an MCP event kind when schedule.type is \"mcp_event\""
                .into(),
        );
    }
    if let Some(Some(filter)) = trigger.filter.as_ref() {
        validate_mcp_event_filter(filter)?;
    }
    Ok(())
}

pub(super) fn validate_thread_event_trigger(trigger: &ScheduleTriggerInput) -> Result<(), String> {
    if trigger.every_ms.is_some()
        || trigger.time_of_day.is_some()
        || trigger.weekdays.as_ref().is_some_and(Option::is_some)
        || trigger.sets_webhook_options()
        || trigger.capture_mode.as_ref().is_some_and(Option::is_some)
        || trigger.server.is_some()
    {
        return Err(
            "thread_event schedules take only eventKind and filter (no timer, webhook or server fields)"
                .into(),
        );
    }
    if !matches!(trigger.event_kind, Some(EventKindInput::Thread(_))) {
        return Err(
            "schedule.eventKind is required and must be a thread event kind (thread.completed, thread.needs_input, thread.failed, approval.requested or pr.updated) when schedule.type is \"thread_event\""
                .into(),
        );
    }
    if let Some(Some(filter)) = trigger.filter.as_ref() {
        if filter.method.is_some() || filter.uri_prefix.is_some() {
            return Err("thread_event schedule.filter takes only payload".into());
        }
        thread_event_filter(filter)
            .validate_and_normalize()
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// The stored thread event filter of a `thread_event` trigger input (payload predicates only).
pub fn thread_event_filter(
    filter: &McpEventFilterInput,
) -> crate::scheduled_tasks::StoredThreadEventFilter {
    crate::scheduled_tasks::StoredThreadEventFilter {
        payload: filter.payload.as_ref().map(|list| {
            list.iter()
                .map(crate::core::mcp_ops::convert_webhook_filter)
                .collect()
        }),
    }
}
