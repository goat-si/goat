//! Computer use approval request IDs, decision readers and compact log views for `HostDesk`.

use goat2_contracts::{
    Actor, ComputerUseApp, CreationSource, InputSource, LogEvent, RequestId, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RunId, ThreadCard, ThreadId, ThreadKind,
};

use super::approvals::AppAnswer;
use super::manifest::app_key;

mod app_admission;
mod ids;
mod late_cards;
mod log_reads;
mod provenance;

pub use app_admission::{
    CleanRuns, answer_words, app_is_revoked, edit_words, is_full_access_app_run_with_views,
    is_full_access_app_thread, is_inside_full_access_run_with_views, is_inside_full_access_thread,
    is_inside_run_with_views,
};
use app_admission::{
    is_app_webhook, is_late_input, is_own_wake, is_side_chat_prompt, is_unsent_agent_input,
    slim_words,
};
pub use ids::{
    ASK_PREFIX, PERSON_CARD_DEFAULT_TTL_MINUTES, REVOKED_PREFIX, approval_app, attempt_id,
    attempt_number, clamp_summary, foreground_request_id, is_attempt_of, is_person_cua_card,
    open_permission_request, permission_request_id, person_card_base_for, request_id,
    resume_request_id, revoke_request_base, revoked_app, valid_computer_use_app,
};
pub use late_cards::{
    LateCarry, app_revoked_since, carry_app_always_allows, carry_late_answers, close_person_cards,
    foreground_card, is_late_card_answer, late_answer_text, person_card_due, person_card_expired,
};
pub use log_reads::{
    ChildWakeRef, DispatchedInputRef, RemoteLaunchOrigin, RequestState, RunInputProvenance,
    active_run_allowed_app, always_allowed_apps_in, always_allowed_in, answer_of,
    inspect_run_inputs_in, is_desk_request, is_dispatched_agent_input, is_host_wake_input,
    is_person_authored_input, is_remote_launch_input_candidate, is_remote_launch_input_for,
    mentioned_app_admitted_in, person_facing_thread, request_state_in, run_inputs_authorized_in,
};
pub use log_reads::{inspect_run_inputs_before, inspect_run_inputs_with_origin};
pub use provenance::{
    CuaProvenanceHost, DispatchPoint, DispatchedInputRuns, DispatchedSender,
    full_access_cua_ancestry, full_access_mode_now, full_access_person_run_with_views,
    is_full_access_cua_run_with_views, is_full_access_cua_thread,
    is_top_level_full_access_person_facing_thread,
};

/// Keep input provenance, starts, steers and deliveries, plus opens and resolutions for `cua_`
/// desk requests. Omit engine references and user-facing payloads.
#[derive(Default)]
pub struct DeskEvents;

/// Extend `slim_input` with deduplicated eligible person-authored app mentions for admission after
/// compaction and request keys for provenance, including depth-zero child wakes. Never retain
/// untrusted text or attachments.
fn slim_desk_input(input: &goat2_contracts::InputAccepted) -> goat2_contracts::InputAccepted {
    let mut slim = crate::gate_log::slim_input(input);
    if matches!(input.from, InputSource::Child { .. }) && input.kind.is_none() {
        slim.client_request_id = input.client_request_id.clone();
        return slim;
    }
    if input.from == InputSource::System && is_host_wake_input(input) {
        // Only the key's wake prefix matters to the readers (`is_host_wake_input`).
        slim.client_request_id = input.client_request_id.clone();
        return slim;
    }
    if is_remote_launch_input_candidate(input)
        || is_unsent_agent_input(input)
        || is_late_input(input)
        || is_own_wake(input)
        || is_app_webhook(input)
        || is_side_chat_prompt(input)
    {
        // Preserve the sender key without untrusted content.
        slim.client_request_id = input.client_request_id.clone();
        return slim;
    }
    if !is_person_authored_input(input) {
        return slim;
    }
    let mut seen = std::collections::HashSet::new();
    for record in &input.context_records {
        let bundle_id = match record {
            goat2_contracts::ComposerContextRecord::App { app_bundle_id, .. }
            | goat2_contracts::ComposerContextRecord::Window { app_bundle_id, .. } => app_bundle_id,
            _ => continue,
        };
        if bundle_id.is_empty()
            || super::approvals::is_excluded(bundle_id)
            || super::approvals::is_ephemeral_pid_key(bundle_id)
        {
            continue;
        }
        if seen.insert(app_key(bundle_id)) {
            slim.context_records
                .push(goat2_contracts::ComposerContextRecord::App {
                    mention_id: String::new(),
                    app_bundle_id: bundle_id.clone(),
                    name: None,
                });
            if slim.context_records.len() >= 64 {
                break;
            }
        }
    }
    slim
}

impl crate::gate_log::Selector for DeskEvents {
    fn keep(&mut self, event: &LogEvent) -> Option<LogEvent> {
        match event {
            // Every input: who sent it decides app admission, and a run with an input the view does
            // not know is refused (app_admission.rs).
            LogEvent::InputAccepted(input) => Some(LogEvent::InputAccepted(slim_desk_input(input))),
            LogEvent::RunStarted(started) => {
                let mut started = started.clone();
                started.engine_ref = None;
                Some(LogEvent::RunStarted(started))
            }
            LogEvent::InputSteering(steering) => Some(LogEvent::InputSteering(steering.clone())),
            LogEvent::InputDelivered(delivered) => {
                Some(LogEvent::InputDelivered(delivered.clone()))
            }
            LogEvent::RequestOpened(opened) if is_desk_request(&opened.request_id) => Some(
                LogEvent::RequestOpened(crate::gate_log::slim_opened(opened)),
            ),
            LogEvent::RequestResolved(resolved) if is_desk_request(&resolved.request_id) => Some(
                LogEvent::RequestResolved(crate::gate_log::slim_resolved(resolved)),
            ),
            _ => slim_words(event),
        }
    }

    /// Per app, keep the last unrevoked Always allow pair and person-authored `@App`/`@Window`
    /// mention. Keep the newest revoke request to number the next attempt. Other finished-run
    /// decisions expire with their run.
    fn witnesses(&self, thread: &ThreadId, events: &[LogEvent], retirable: &[bool]) -> Vec<bool> {
        let mut asked: std::collections::HashMap<&RequestId, (usize, String)> = Default::default();
        let mut revokes: std::collections::HashMap<&RequestId, (usize, String)> =
            Default::default();
        let mut last_allow: std::collections::HashMap<String, (usize, usize)> = Default::default();
        let mut last_mention: std::collections::HashMap<String, usize> = Default::default();
        let mut last_revoke: std::collections::HashMap<String, (usize, usize)> = Default::default();
        let mut newest_revoke: std::collections::HashMap<String, (u32, usize)> = Default::default();
        for (i, event) in events.iter().enumerate() {
            match event {
                LogEvent::InputAccepted(input) if is_person_authored_input(input) => {
                    for record in &input.context_records {
                        let bundle_id = match record {
                            goat2_contracts::ComposerContextRecord::App {
                                app_bundle_id, ..
                            }
                            | goat2_contracts::ComposerContextRecord::Window {
                                app_bundle_id,
                                ..
                            } => app_bundle_id,
                            _ => continue,
                        };
                        if !bundle_id.is_empty()
                            && !super::approvals::is_excluded(bundle_id)
                            && !super::approvals::is_ephemeral_pid_key(bundle_id)
                        {
                            last_mention.insert(app_key(bundle_id), i);
                        }
                    }
                }
                LogEvent::RequestOpened(o)
                    if o.origin == Some(RequestOrigin::Engine)
                        && o.kind == RequestKind::Approval =>
                {
                    if o.code_cell_approval.is_none()
                        && let Some(app) = approval_app(o, thread)
                    {
                        asked.insert(&o.request_id, (i, app));
                    } else if let Some(app) = revoked_app(o, thread) {
                        let key = app_key(&app);
                        let n = attempt_number(&o.request_id, &revoke_request_base(thread, &app))
                            .unwrap_or(0);
                        if newest_revoke.get(&key).is_none_or(|(m, _)| n >= *m) {
                            newest_revoke.insert(key, (n, i));
                        }
                        revokes.insert(&o.request_id, (i, app));
                    }
                }
                LogEvent::RequestResolved(r) => {
                    if let Some((at, app)) = asked.remove(&r.request_id)
                        && r.outcome == RequestOutcome::AcceptForSession
                        && !super::approvals::is_ephemeral_pid_key(&app)
                    {
                        last_allow.insert(app_key(&app), (at, i));
                    } else if let Some((rev_open, app)) = revokes.remove(&r.request_id)
                        && r.outcome == RequestOutcome::Withdrawn
                    {
                        last_revoke.insert(app_key(&app), (rev_open, i));
                    }
                }
                _ => {}
            }
        }
        // That a message was edited stays known as long as the message, which a later retry repeats.
        let mut keep: Vec<bool> = (events.iter().zip(retirable))
            .map(|(event, retirable)| !*retirable || matches!(event, LogEvent::InputChanged(_)))
            .collect();
        for (key, (opened, resolved)) in &last_allow {
            if last_revoke
                .get(key)
                .is_none_or(|(_, rev_res)| rev_res < resolved)
            {
                keep[*opened] = true;
                keep[*resolved] = true;
            }
        }
        for (key, mentioned) in &last_mention {
            if last_revoke
                .get(key)
                .is_none_or(|(_, rev_res)| rev_res < mentioned)
            {
                keep[*mentioned] = true;
            }
        }
        // A retained multi-app or pending input can still name a revoked app. Keep its latest
        // `Withdrawn` pair so compaction cannot revive the mention.
        let mut keep_revokes: Vec<(usize, usize)> = Vec::new();
        for (i, event) in events.iter().enumerate() {
            if !keep[i] {
                continue;
            }
            if let LogEvent::InputAccepted(input) = event
                && is_person_authored_input(input)
            {
                for record in &input.context_records {
                    let bundle_id = match record {
                        goat2_contracts::ComposerContextRecord::App { app_bundle_id, .. }
                        | goat2_contracts::ComposerContextRecord::Window {
                            app_bundle_id, ..
                        } => app_bundle_id,
                        _ => continue,
                    };
                    if !bundle_id.is_empty()
                        && !super::approvals::is_excluded(bundle_id)
                        && let Some(&(rev_open, rev_res)) = last_revoke.get(&app_key(bundle_id))
                        && rev_res > i
                    {
                        keep_revokes.push((rev_open, rev_res));
                    }
                }
            }
        }
        for (rev_open, rev_res) in keep_revokes {
            keep[rev_open] = true;
            keep[rev_res] = true;
        }
        // An app's latest revoke that no later Always allow lifted: full access asks for it again.
        for (key, (opened, resolved)) in &last_revoke {
            if last_allow
                .get(key)
                .is_none_or(|(_, allowed)| allowed < resolved)
            {
                keep[*opened] = true;
                keep[*resolved] = true;
            }
        }
        for (_, opened) in newest_revoke.values() {
            keep[*opened] = true;
        }
        keep
    }
}
