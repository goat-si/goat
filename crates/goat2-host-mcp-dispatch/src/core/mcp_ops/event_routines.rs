//! Routines that requests or messages from outside start: `webhook` and `app_event`. An agent may set them up,
//! change them or delete them only in the main bot's own chat, on the person's own unchanged messages. A person does
//! it in Settings. Every other schedule keeps the rules of [crate::scheduled_tasks::gate].

use super::*;
use crate::mcp::schedule::ScheduleTriggerInput;

/// Whether the person asked for this in the main bot's chat. The reason codes are those of
/// `bot.proactive_update`, which has the same rule.
pub(crate) fn person_asked(host: &Host, caller: &Caller) -> Result<(), Box<SurfaceResult>> {
    goat2_host_bot::bot::proactive::chat_tool::persons_request(host, caller).map_err(|reason| {
        let message = match reason {
            "not_main_bot" => EVENT_ROUTINES_ARE_THE_PERSONS.to_owned(),
            _ => format!("{EVENT_ROUTINES_ARE_THE_PERSONS} This run holds more than the person's own unchanged messages; ask them to say it again in this chat."),
        };
        Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            reason,
            message,
            false,
        ))
    })
}

/// Whether a routine is one of these, as it is stored now. Unreadable counts as yes.
pub(crate) fn is_event_routine(host: &Host, id: &str) -> bool {
    match host.scheduled_tasks().get_task(id) {
        Ok(task) => task.is_some_and(|task| task.schedule.is_event_driven()),
        Err(_) => true,
    }
}

/// An agent never holds a signing secret, so it cannot send one.
pub(super) fn inline_secret_refusal(
    trigger: Option<&ScheduleTriggerInput>,
) -> Option<SurfaceResult> {
    trigger
        .is_some_and(ScheduleTriggerInput::has_inline_secret)
        .then(|| {
            err(
                ErrorCode::InvalidRequest,
                "inline_secret_refused",
                "signature.secret is not accepted. Ask the person with goat_handoff_create and pass its secretRef as signature.secretRef; never ask for the secret in the chat.",
            )
        })
}

/// The connections an `app_event` routine can listen to. Labels are written by other people.
pub(super) fn connections(host: &Host) -> Value {
    let list: Vec<Value> = host
        .scheduled_tasks()
        .app_event_catalog()
        .into_iter()
        .filter(|item| item.available)
        .map(|item| {
            json!({
                "provider": item.provider,
                "connectionId": item.connection_id,
                "label": item.label,
                "eventTypes": item.event_types,
            })
        })
        .collect();
    json!(list)
}

/// Refuses a connection this host does not have, and names the ones it has.
pub(super) fn unknown_connection(
    host: &Host,
    trigger: Option<&ScheduleTriggerInput>,
) -> Option<SurfaceResult> {
    let trigger = trigger.filter(|t| t.provider.is_some())?;
    let wanted = trigger.connection_id.as_deref().unwrap_or_default().trim();
    let known = host.scheduled_tasks().app_event_catalog();
    if known.iter().any(|item| {
        item.available && Some(item.provider) == trigger.provider && item.connection_id == wanted
    }) {
        return None;
    }
    Some(err(
        ErrorCode::NotFound,
        "connection_not_found",
        format!(
            "schedule.connectionId is not a connection of this machine that can start routines. Connections: {}",
            connections(host)
        ),
    ))
}

/// What the bot has to tell the person about a routine it set up.
pub(super) fn with_notice(view: crate::scheduled_tasks::TaskView) -> Value {
    let webhook = view.schedule.is_webhook();
    let event = view.schedule.is_event_driven();
    let mut value = json!(view);
    if event {
        value["next"] = json!(if webhook {
            "Tell the person in one or two short lines what this routine does and that its address is in Settings > Scheduled Tasks. You cannot see the address or its secret."
        } else {
            "Tell the person in one or two short lines which messages start this routine and what it does then."
        });
    }
    value
}
