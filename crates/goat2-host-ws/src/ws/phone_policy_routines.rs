//! The phone policy of routine writes (W2-B09, `HostStatus.mobileRoutineCrud`): create, edit,
//! delete and a signed routine's signing-secret rotation, split out of [super::phone_frame_policy],
//! which sends exactly these four frames here.

use super::*;
use goat2_host_ports::scheduled_tasks::edit::is_local_ui_only_prompt;

/// The scopes a paired owner phone needs to create, edit (beyond `enabled`) or delete a scheduled
/// task, or rotate a signed webhook routine's signing secret: run work (`orchestration:operate`)
/// and change what this machine runs unattended (`settings:write`), as GOAT 1 gates routine edits.
pub const ROUTINE_WRITE_SCOPES: &[&str] = &["orchestration:operate", "settings:write"];

/// Triggers set up only at the desktop: webhooks (URL token, signature scheme and signing secret
/// or `secretRef`), and host-local `mcp_event` / `thread_event` routines (which listen to this
/// host's MCP servers / project threads and are hidden from phone app lists).
fn is_local_ui_only_schedule(schedule: &goat2_contracts::ScheduledTaskSchedule) -> bool {
    matches!(
        schedule,
        goat2_contracts::ScheduledTaskSchedule::Webhook { .. }
            | goat2_contracts::ScheduledTaskSchedule::McpEvent { .. }
            | goat2_contracts::ScheduledTaskSchedule::ThreadEvent { .. }
    )
}

/// A routine frame for another computer: desktop-only. A phone reaches every machine itself (1-hop) and never
/// pivots through a host to another.
pub(super) fn names_another_machine(frame: &ClientFrame) -> bool {
    use goat2_host_peer::remote_settings::{is_routines_frame, settings_machine};
    is_routines_frame(frame) && settings_machine(frame).is_some()
}

/// The policy of one routine write frame.
pub(super) fn routine_write_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        // Pause and resume keep the operate scope alone (Verdict 49). Any other edit needs an owner
        // phone with ROUTINE_WRITE_SCOPES (W2-B09, HostStatus.mobileRoutineCrud). A gate script is a
        // shell command this machine runs unattended, so gate_script and gate_timeout_ms stay
        // local-UI only, including null (clearing one), and so does a team-routine prompt (it acquires
        // full access and runs nested gates) or the phone's redaction placeholder for one. A webhook
        // schedule (its URL token, signature scheme and signing secret or secretRef) is set up at the
        // desktop: the host ships webhook routines (W1-A), so this boundary refuses it for phones.
        // Destructure every field explicitly (no `..`) so any newly added field needs a security decision.
        ClientFrame::UpdateScheduledTask {
            req_id: _,
            client_request_id: _,
            scheduled_task_id: _,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
            gate_script,
            gate_timeout_ms,
            machine: _,
            expires_at,
        } => {
            // A binding change moves a routine's runs (and a gate's shell) to another thread's folder
            // and runtime mode, which may be a gated or team routine's: bind and unbind stay local-UI.
            if gate_script.is_some()
                || gate_timeout_ms.is_some()
                || bound_thread_id.is_some()
                || prompt.as_deref().is_some_and(is_local_ui_only_prompt)
                || schedule.as_ref().is_some_and(is_local_ui_only_schedule)
            {
                PhoneFramePolicy::LocalUiOnly
            } else if enabled.is_some()
                && title.is_none()
                && prompt.is_none()
                && schedule.is_none()
                && notification_policy.is_none()
                && bound_thread_id.is_none()
                && fresh_session.is_none()
                && expires_at.is_none()
            {
                PhoneFramePolicy::Scope("orchestration:operate")
            } else {
                PhoneFramePolicy::OwnerScopes(ROUTINE_WRITE_SCOPES)
            }
        }
        // Creating a routine from an owner phone (W2-B09). The host validates the schedule as for
        // the desktop; webhook schedules and gate scripts stay local-UI only.
        ClientFrame::CreateScheduledTask {
            req_id: _,
            client_request_id: _,
            project_id: _,
            title: _,
            prompt,
            schedule,
            notification_policy: _,
            enabled: _,
            bound_thread_id: _,
            fresh_session: _,
            gate_script,
            gate_timeout_ms,
            machine: _,
            expires_at: _,
        } => {
            if gate_script.is_some()
                || gate_timeout_ms.is_some()
                || is_local_ui_only_prompt(prompt)
                || is_local_ui_only_schedule(schedule)
            {
                PhoneFramePolicy::LocalUiOnly
            } else {
                PhoneFramePolicy::OwnerScopes(ROUTINE_WRITE_SCOPES)
            }
        }
        // Permanent deletion and a new signing secret: owner phones with both scopes.
        ClientFrame::DeleteScheduledTask { .. }
        | ClientFrame::RotateScheduledTaskWebhookToken { .. } => {
            PhoneFramePolicy::OwnerScopes(ROUTINE_WRITE_SCOPES)
        }
        // phone_frame_policy sends only the four frames above; anything else is refused.
        _ => PhoneFramePolicy::LocalUiOnly,
    }
}
