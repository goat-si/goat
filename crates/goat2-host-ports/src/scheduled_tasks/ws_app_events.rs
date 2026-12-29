//! The owner's WebSocket surface of app event routines (B-05): `list_app_event_catalog`,
//! `test_app_event_task` and `list_app_event_attempts`. `goat2-host-core` routes these frames here
//! through [super::ws_webhooks::execute] (command group 12).

use goat2_contracts::{AppEventProvider, AppEventTransport, ScheduledTaskSchedule};
use goat2_host_channels::app_event_sink::AppEventEnvelope;

use super::app_events::{MAX_ATTEMPTS_PER_TASK, default_event_types};
use super::{ScheduleError, ScheduledTaskService, StoredSchedule};
use crate::api::{Command, CommandValue};
use crate::mcp::schedule::{MAX_ID_UTF16, validate_nonblank_bounded};

/// Longest `text` of a test event.
pub const MAX_TEST_TEXT_CHARS: usize = 8_000;
const DEFAULT_TEST_TEXT: &str = "Test event sent from GOAT routine settings.";

/// Checks a WebSocket `app_event` schedule before conversion (full validation runs on save).
pub fn validate_schedule(schedule: &ScheduledTaskSchedule) -> Result<(), String> {
    match schedule {
        ScheduledTaskSchedule::AppEvent {
            connection_id,
            event_type,
            ..
        } => {
            validate_nonblank_bounded("schedule.connectionId", connection_id, MAX_ID_UTF16)?;
            validate_nonblank_bounded("schedule.eventType", event_type, 128)
        }
        _ => Ok(()),
    }
}

pub fn is_app_event_frame(frame: &Command) -> bool {
    matches!(
        frame,
        Command::ListAppEventCatalog { .. }
            | Command::TestAppEventTask { .. }
            | Command::ListAppEventAttempts { .. }
    )
}

fn check_id(field: &str, value: &str) -> Result<(), ScheduleError> {
    validate_nonblank_bounded(field, value, MAX_ID_UTF16).map_err(ScheduleError::InvalidRequest)
}

/// A synthetic event for one routine: same intake as a real one, scoped to that routine.
fn test_event(
    svc: &ScheduledTaskService,
    schedule: &StoredSchedule,
    task_id: &str,
    text: Option<String>,
) -> Result<AppEventEnvelope, ScheduleError> {
    let StoredSchedule::AppEvent {
        provider,
        connection_id,
        account_id,
        event_type,
        config,
        ..
    } = schedule
    else {
        return Err(ScheduleError::InvalidRequest(format!(
            "scheduled task '{task_id}' is not an app event routine"
        )));
    };
    let transport = config.transport.unwrap_or(AppEventTransport::Push);
    let event_type = if event_type == "*" {
        default_event_types(*provider, transport)[0].to_owned()
    } else {
        event_type.clone()
    };
    let text = text
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_TEST_TEXT.to_owned());
    let now = svc.now_ms();
    let channel_id = config.channel_ids.as_ref().and_then(|c| c.first().cloned());
    let payload = match provider {
        AppEventProvider::Email => {
            let sender = config
                .allowed_senders
                .as_ref()
                .and_then(|s| s.first())
                .map(|s| {
                    if s.starts_with('@') {
                        format!("test{s}")
                    } else {
                        s.clone()
                    }
                })
                .unwrap_or_else(|| "test@example.invalid".to_owned());
            serde_json::json!({
                "messageId": null,
                "senderAddress": sender,
                "rawFrom": sender,
                "replyTo": null,
                "recipients": config.recipient_filter.iter().collect::<Vec<_>>(),
                "subject": config.subject_contains.clone().unwrap_or_else(|| "Test event".into()),
                "bodyText": "",
                "threadKey": format!("test-{now}"),
                "dedupKey": format!("test-{now}"),
                "headers": {},
                "attachments": [],
                "authVerified": true
            })
        }
        AppEventProvider::Github => serde_json::json!({
            "repository": config.repositories.as_ref().and_then(|r| r.first()),
            "branch": config.branches.as_ref().and_then(|b| b.first()),
            "text": text,
        }),
        _ => serde_json::json!({
            "channelId": channel_id,
            "reaction": config.emoji.as_ref().and_then(|e| e.first()),
            "text": text,
        }),
    };
    Ok(AppEventEnvelope {
        provider: *provider,
        connection_id: connection_id.clone(),
        account_id: account_id.clone(),
        event_type,
        channel_id,
        conversation_key: Some(format!("test:{task_id}")),
        sender_id: Some("owner-test".to_owned()),
        dedup_key: format!("test:{}", uuid::Uuid::new_v4().simple()),
        text,
        payload,
        ingress_signature_verified: true,
        received_at_ms: now,
    })
}

/// Runs one app event routine frame for the owner.
pub fn execute(svc: &ScheduledTaskService, frame: Command) -> Result<CommandValue, ScheduleError> {
    match frame {
        Command::ListAppEventCatalog { .. } => Ok(CommandValue {
            app_event_catalog: Some(svc.app_event_catalog()),
            ..CommandValue::default()
        }),
        Command::TestAppEventTask {
            scheduled_task_id,
            text,
            ..
        } => {
            check_id("scheduledTaskId", &scheduled_task_id)?;
            if text
                .as_deref()
                .is_some_and(|t| t.chars().count() > MAX_TEST_TEXT_CHARS)
            {
                return Err(ScheduleError::InvalidRequest(
                    "text must be at most 8000 characters".to_owned(),
                ));
            }
            let task = svc.get_task(&scheduled_task_id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{scheduled_task_id}' not found"))
            })?;
            if !task.enabled {
                return Err(ScheduleError::InvalidRequest(
                    "turn the routine on before sending a test event".to_owned(),
                ));
            }
            super::starts::check_started(&task, svc.now_ms())?;
            let event = test_event(svc, &task.schedule, &task.id, text)?;
            let attempt = svc
                .admit_app_event(event, Some(&task.id))?
                .into_iter()
                .next()
                .ok_or_else(|| {
                    ScheduleError::InvalidRequest(
                        "the routine does not listen to its own test event".to_owned(),
                    )
                })?;
            Ok(CommandValue {
                app_event_attempt: Some(Box::new(attempt)),
                ..CommandValue::default()
            })
        }
        Command::ListAppEventAttempts {
            scheduled_task_id, ..
        } => {
            check_id("scheduledTaskId", &scheduled_task_id)?;
            let task = svc.get_task(&scheduled_task_id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{scheduled_task_id}' not found"))
            })?;
            let attempts = svc
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .list_app_event_attempts(&task.id, MAX_ATTEMPTS_PER_TASK)?;
            Ok(CommandValue {
                app_event_attempts: Some(attempts),
                ..CommandValue::default()
            })
        }
        _ => Err(ScheduleError::InvalidRequest(
            "unexpected app event routine command".to_owned(),
        )),
    }
}
