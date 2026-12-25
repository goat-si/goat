//! What an agent may not do to a routine on its own. Every agent path (a tool call here, another machine's) asks here,
//! under the store lock. People in the app are not asked.

use super::{ScheduleError, TaskRecord, UpdateTaskRequest};

/// The refusal an agent gets, and where the person does it instead.
pub const EVENT_ROUTINES_ARE_THE_PERSONS: &str = "Routines started by a webhook or an app event are set up by the person: in Settings > Scheduled Tasks, or by asking the main bot in its own chat.";

pub const PAUSE_BEFORE_REMOVING_THE_GATE: &str = "This routine is on and its gateScript decides when it runs. Pause it first (schedule.update with enabled: false), then delete it or remove the gateScript.";

/// An agent changes a routine started by a webhook or an app event only when the person asked for it in the main bot's
/// chat, and never takes the gate script off a routine that stays on.
pub fn allow_agent_update(
    task: &TaskRecord,
    req: &UpdateTaskRequest,
    person_asked: bool,
) -> Result<(), ScheduleError> {
    allow_event_routine(task, person_asked)?;
    let drops_gate = (req.gate_script.as_ref()).is_some_and(|gate| {
        gate.as_deref()
            .is_none_or(|script| script.trim().is_empty())
    });
    if drops_gate && req.enabled != Some(false) {
        return keep_active_gate(task);
    }
    Ok(())
}

/// [allow_agent_update] for a deletion, which takes the gate script with it.
pub fn allow_agent_delete(task: &TaskRecord, person_asked: bool) -> Result<(), ScheduleError> {
    allow_event_routine(task, person_asked)?;
    keep_active_gate(task)
}

fn allow_event_routine(task: &TaskRecord, person_asked: bool) -> Result<(), ScheduleError> {
    if task.schedule.is_event_driven() && !person_asked {
        return Err(ScheduleError::PermissionDenied(
            EVENT_ROUTINES_ARE_THE_PERSONS.to_owned(),
        ));
    }
    Ok(())
}

fn keep_active_gate(task: &TaskRecord) -> Result<(), ScheduleError> {
    if task.enabled && task.gate_script.is_some() {
        return Err(ScheduleError::Conflict(
            PAUSE_BEFORE_REMOVING_THE_GATE.to_owned(),
        ));
    }
    Ok(())
}
