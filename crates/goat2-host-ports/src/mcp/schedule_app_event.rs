//! `schedule.*` MCP input for the `app_event` trigger and for `startsAt` and `expiresAt`. A child of [super]
//! (split out to keep `schedule.rs` under the file-size ratchet).

use super::{ScheduleCreateArgs, ScheduleTriggerInput, ScheduleTriggerKind, ScheduleUpdateArgs};
use crate::scheduled_tasks::app_events::{AppEventScheduleParts, validate_app_event_schedule};
use crate::scheduled_tasks::expiry::parse_expires_at;
use crate::scheduled_tasks::starts::{check_window, parse_starts_at};
use crate::scheduled_tasks::{StoredSchedule, UpdateTaskRequest};

impl ScheduleTriggerKind {
    /// Whether requests or messages from outside start the routine. Only the person sets these up.
    pub fn is_event_driven(self) -> bool {
        matches!(self, Self::Webhook | Self::AppEvent)
    }
}

impl ScheduleTriggerInput {
    /// Whether the call carries a signing secret in plain text.
    pub fn has_inline_secret(&self) -> bool {
        let mut signature = self.signature.iter().flatten();
        signature.any(|sig| sig.secret.is_some())
    }

    fn app_event_fields_set(&self) -> bool {
        self.provider.is_some()
            || self.connection_id.is_some()
            || self.account_id.is_some()
            || self.event_type.is_some()
            || self.config.is_some()
            || self.coalesce_window_seconds.is_some()
            || self.same_conversation.is_some()
    }
}

impl ScheduleCreateArgs {
    /// `startsAt` in milliseconds; [super::validate_create] has checked it.
    pub fn starts_at_ms(&self) -> Option<i64> {
        self.starts_at
            .as_deref()
            .and_then(|raw| parse_starts_at(raw).ok())
    }

    /// `expiresAt` in milliseconds; [super::validate_create] has checked it.
    pub fn expires_at_ms(&self) -> Option<i64> {
        self.expires_at
            .as_deref()
            .and_then(|raw| parse_expires_at(raw).ok())
    }
}

impl ScheduleUpdateArgs {
    /// `startsAt` in milliseconds: none keeps the stored start, `Some(None)` removes it.
    pub fn starts_at_ms(&self) -> Option<Option<i64>> {
        self.starts_at
            .as_ref()
            .map(|start| start.as_deref().and_then(|raw| parse_starts_at(raw).ok()))
    }

    /// `expiresAt` in milliseconds: none keeps the stored end, `Some(None)` removes it.
    pub fn expires_at_ms(&self) -> Option<Option<i64>> {
        self.expires_at
            .as_ref()
            .map(|end| end.as_deref().and_then(|raw| parse_expires_at(raw).ok()))
    }

    /// The change this call makes to the start, the end and whose task it is, for the update request's other fields to
    /// join. Only a new prompt of the owner makes the task theirs again. For somebody else a script alone is enough.
    pub fn window_change(&self, is_outside: bool) -> UpdateTaskRequest {
        let writes = self.prompt.is_some() || (is_outside && self.gate_script.is_some());
        UpdateTaskRequest {
            is_outside: writes.then_some(is_outside),
            starts_at_ms: self.starts_at_ms(),
            expires_at_ms: self.expires_at_ms(),
            ..Default::default()
        }
    }
}

/// Both times are readable, and the start is before the end when a call has both.
pub(super) fn validate_window(
    starts_at: Option<&str>,
    expires_at: Option<&str>,
) -> Result<(), String> {
    let start = starts_at.map(parse_starts_at).transpose()?;
    let end = expires_at.map(parse_expires_at).transpose()?;
    check_window(start, end)
}

pub(super) fn reject_app_event_fields(trigger: &ScheduleTriggerInput) -> Result<(), String> {
    if trigger.kind != ScheduleTriggerKind::AppEvent && trigger.app_event_fields_set() {
        return Err(
            "schedule.provider, connectionId, accountId, eventType, config, coalesceWindowSeconds and sameConversation are only valid for app_event schedules"
                .into(),
        );
    }
    Ok(())
}

pub(super) fn validate_app_event_trigger(trigger: &ScheduleTriggerInput) -> Result<(), String> {
    let set = |field: &Option<Option<_>>| field.as_ref().is_some_and(Option::is_some);
    if trigger.every_ms.is_some()
        || trigger.time_of_day.is_some()
        || trigger.weekdays.as_ref().is_some_and(Option::is_some)
        || trigger.signature.as_ref().is_some_and(Option::is_some)
        || trigger
            .max_delivery_age_minutes
            .as_ref()
            .is_some_and(Option::is_some)
        || trigger.dedupe.as_ref().is_some_and(Option::is_some)
        || set(&trigger.allow_checks_without_pull_request)
        || set(&trigger.capture_mode)
        || trigger.has_routing_fields()
        || trigger.server.is_some()
        || trigger.event_kind.is_some()
        || trigger.filter.is_some()
    {
        return Err(
            "app_event schedules take only provider, connectionId, accountId, eventType, config, filters, coalesceWindowSeconds and sameConversation"
                .into(),
        );
    }
    let Some(parts) = parts(trigger) else {
        return Err("schedule.provider is required when schedule.type is \"app_event\"".into());
    };
    for (index, filter) in trigger.filters.iter().flatten().flatten().enumerate() {
        super::validate_webhook_filter(index, filter)?;
    }
    validate_app_event_schedule(parts)
        .map(drop)
        .map_err(|error| error.to_string())
}

fn parts(trigger: &ScheduleTriggerInput) -> Option<AppEventScheduleParts> {
    Some(AppEventScheduleParts {
        provider: trigger.provider?,
        connection_id: trigger.connection_id.clone().unwrap_or_default(),
        account_id: trigger.account_id.clone(),
        event_type: trigger.event_type.clone().unwrap_or_default(),
        config: trigger.config.clone().unwrap_or_default(),
        filters: trigger.filters.iter().flatten().next().map(|list| {
            list.iter()
                .map(crate::core::mcp_ops::convert_webhook_filter)
                .collect()
        }),
        coalesce_window_seconds: trigger.coalesce_window_seconds,
        same_conversation: trigger.same_conversation.unwrap_or(false),
    })
}

/// The stored form of an `app_event` trigger. None without a provider.
pub fn app_event_schedule(trigger: &ScheduleTriggerInput) -> Option<StoredSchedule> {
    let parts = parts(trigger)?;
    Some(StoredSchedule::AppEvent {
        provider: parts.provider,
        connection_id: parts.connection_id,
        account_id: parts.account_id,
        event_type: parts.event_type,
        config: parts.config,
        filters: parts.filters,
        coalesce_window_seconds: parts.coalesce_window_seconds,
        same_conversation: parts.same_conversation,
    })
}
