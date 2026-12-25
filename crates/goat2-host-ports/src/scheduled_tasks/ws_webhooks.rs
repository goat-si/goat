//! The owner's WebSocket surface of webhook routines (B-03): `list_webhook_deliveries`,
//! `test_webhook_task`, `replay_webhook_delivery` and `rotate_webhook_token`, and the
//! write-only signing secret of a WebSocket webhook schedule. `goat2-host-core` dispatches the
//! frames here (command group 12).

use goat2_contracts::{ScheduledTaskSchedule, ScheduledTaskWebhookSignature};

use super::{ScheduleError, ScheduledTaskService};
use crate::api::{Command, CommandValue};
use crate::mcp::schedule::{MAX_ID_UTF16, validate_nonblank_bounded};

/// Largest `body` a `test_webhook_task` frame may carry.
pub const MAX_TEST_BODY_BYTES: usize = 65_536;

/// Checks a WebSocket webhook signature before it is converted.
pub fn validate_signature(signature: Option<&ScheduledTaskWebhookSignature>) -> Result<(), String> {
    let Some(sig) = signature else {
        return Ok(());
    };
    validate_nonblank_bounded("schedule.signature.header", &sig.header, MAX_ID_UTF16)?;
    if let Some(encoding) = sig.encoding.as_deref()
        && !matches!(encoding, "hex" | "base64")
    {
        return Err("schedule.signature.encoding must be \"hex\" or \"base64\"".into());
    }
    if sig.secret.as_deref().is_some_and(|v| v.trim().is_empty()) {
        return Err("schedule.signature.secret must not be blank".into());
    }
    Ok(())
}

/// The write-only signing secret of a WebSocket webhook schedule, taken before the schedule is
/// converted (the stored schedule never holds it).
pub fn secret(schedule: &ScheduledTaskSchedule) -> Option<String> {
    match schedule {
        ScheduledTaskSchedule::Webhook {
            signature: Some(sig),
            ..
        } => sig.secret.clone().filter(|s| !s.trim().is_empty()),
        _ => None,
    }
}

/// `(preserve filters, preserve dedupe)` for a WebSocket schedule update: an omitted `filters` or
/// `dedupe` keeps the stored one (the contract's "Omitted: keep stored. [] clears.", as MCP does).
pub fn preserve_flags(schedule: Option<&ScheduledTaskSchedule>) -> (bool, bool) {
    match schedule {
        Some(ScheduledTaskSchedule::Webhook {
            filters, dedupe, ..
        }) => (filters.is_none(), dedupe.is_none()),
        _ => (false, false),
    }
}

fn check_id(field: &str, value: &str) -> Result<(), ScheduleError> {
    validate_nonblank_bounded(field, value, MAX_ID_UTF16).map_err(ScheduleError::InvalidRequest)
}

/// Runs one webhook routine frame for the owner (no project restriction, like the other
/// scheduled task frames).
pub fn execute(svc: &ScheduledTaskService, frame: Command) -> Result<CommandValue, ScheduleError> {
    if super::ws_app_events::is_app_event_frame(&frame) {
        return super::ws_app_events::execute(svc, frame);
    }
    match frame {
        Command::ListWebhookDeliveries {
            scheduled_task_id,
            delivery_id,
            ..
        } => {
            check_id("scheduledTaskId", &scheduled_task_id)?;
            let deliveries = match delivery_id.as_deref() {
                Some(delivery_id) => {
                    check_id("deliveryId", delivery_id)?;
                    vec![svc.get_delivery(&scheduled_task_id, delivery_id, None)?]
                }
                None => svc.list_deliveries(&scheduled_task_id, None)?,
            };
            Ok(CommandValue {
                webhook_deliveries: Some(deliveries.into_iter().map(Into::into).collect()),
                ..CommandValue::default()
            })
        }
        Command::TestWebhookTask {
            scheduled_task_id,
            body,
            ..
        } => {
            check_id("scheduledTaskId", &scheduled_task_id)?;
            if body
                .as_deref()
                .is_some_and(|b| b.len() > MAX_TEST_BODY_BYTES)
            {
                return Err(ScheduleError::InvalidRequest(
                    "body must be at most 65536 bytes".to_owned(),
                ));
            }
            let id = svc.send_owner_webhook(&scheduled_task_id, body, None, None)?;
            Ok(CommandValue {
                webhook_delivery_id: Some(id),
                ..CommandValue::default()
            })
        }
        Command::PauseThreadAutomations { thread_id, .. } => {
            check_id("threadId", thread_id.as_str())?;
            Ok(CommandValue {
                paused_scheduled_task_ids: Some(svc.pause_thread_automations(&thread_id)?),
                ..CommandValue::default()
            })
        }
        Command::ReplayWebhookDelivery {
            scheduled_task_id,
            delivery_id,
            ..
        } => {
            check_id("scheduledTaskId", &scheduled_task_id)?;
            check_id("deliveryId", &delivery_id)?;
            let id = svc.send_owner_webhook(&scheduled_task_id, None, Some(&delivery_id), None)?;
            Ok(CommandValue {
                webhook_delivery_id: Some(id),
                ..CommandValue::default()
            })
        }
        Command::RotateWebhookToken {
            scheduled_task_id, ..
        } => {
            check_id("scheduledTaskId", &scheduled_task_id)?;
            let view = svc.rotate_webhook_token(&scheduled_task_id, None)?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        _ => Err(ScheduleError::InvalidRequest(
            "unexpected webhook routine command".to_owned(),
        )),
    }
}
