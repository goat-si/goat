//! The host's needs-you requests as the app engine's [ApprovalDesk]: one approval per thread,
//! run and app, opened in the thread's log, and its answer read back from the log. It is a
//! RequestKind::Approval so that only a person can answer it (bot::decisions::human_required;
//! E2 review P1: a decision would be answerable by the parent agent). The person's outcome maps
//! to GOAT 2's scopes (docs/parity/computer-use-approvals.md): Accept = Allow once,
//! AcceptForSession = Always allow (for this conversation), Decline = Deny; anything else
//! (cancel, withdrawn, the run's end) decides nothing. v1 asked
//! through the computer_use.request / computer_use.grant handoff (ComputerUseLeases.ts @
//! 25cd07b7ba5); GOAT 2 shows the same choice on the needs-you card.

use std::sync::OnceLock;

use async_trait::async_trait;
use goat2_contracts::{
    Actor, ComputerUseApp, CreationSource, InputSource, LogEvent, RequestId, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RunId, ThreadCard, ThreadId, ThreadKind,
};

use super::approvals::AppAnswer;
use super::engine::ApprovalDesk;
use super::manifest::app_key;
use crate::core::Host;

#[derive(Default)]
enum DeskAuditState {
    #[default]
    Unattached,
    Open(std::sync::Arc<super::audit_log::AuditLog>),
    /// The audit could not open. The directory lock it already took (if any) stays here, so the
    /// next attempt reuses it instead of releasing and retaking it (see `AuditDirLock`).
    Failed(std::path::PathBuf, Option<super::audit_lock::AuditDirLock>),
}

/// The desk for the host it is attached to after the host opens (the engine is built first).
/// It holds the host weakly: the host owns the engine, which owns the desk (E2 review P3).
#[derive(Default)]
pub struct HostDesk {
    host: OnceLock<std::sync::Weak<crate::core::Inner>>,
    audit: std::sync::Mutex<DeskAuditState>,
    /// Shared audit failure snapshot updated under the serialized writer/open lock and read by
    /// status/activity paths without blocking on audit I/O.
    audit_status: std::sync::Arc<std::sync::Mutex<Option<super::audit_log::AuditFailure>>>,
    #[cfg(test)]
    on_audit_enter: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    /// Revokes since the engine last looked: (thread, app_key) -> app. The running engine drops
    /// these apps at once; the log record keeps them revoked for later runs and restarts.
    /// Deduplicated and bounded; on overflow `revoke_all` forces a fail-closed cache drop.
    revoked: std::sync::Mutex<std::collections::BTreeMap<(ThreadId, String), String>>,
    /// Set if `revoked` overflows its cap so the engine drops all cached allows fail-closed
    /// rather than silently losing a pending revocation.
    revoke_all: std::sync::atomic::AtomicBool,
    /// Optional synchronous signal registered by `CuaAppEngine` so revocations and thread mode
    /// changes immediately fence and wake `LiveFramesHub`.
    live_frames_signal: OnceLock<std::sync::Arc<super::live_frames::LiveStateSignal>>,
    /// What the desk read of each thread's log (gate_log.rs): a call reads only the lines written
    /// since the previous one, bound to the thread's incarnation (P1-03.7 (c)).
    views: std::sync::Arc<crate::gate_log::LogViews<DeskEvents>>,
}

/// What the desk keeps of a thread's log (everything `request_state_in`, `always_allowed_in`,
/// `always_allowed_apps_in`, `person_started_in`, `active_run_allowed_app` and the revoke's next
/// attempt match on, nothing else): a person's `input.accepted` (`from` is `User`; text,
/// attachments, context records and client request id dropped), every `run.started`
/// (`engineRef` dropped), and the `request.opened` (the person-facing text and payloads dropped)
/// / `request.resolved` (only id and outcome) of the desk's own requests (`is_desk_request`:
/// every desk id starts with `cua_`).
#[derive(Default)]
pub struct DeskEvents;

/// Keeps only what `DeskEvents` needs from a person's `InputAccepted`: `slim_input` plus
/// deduplicated, non-excluded `@App` / `@Window` bundle ids on person-authored messages so
/// thread-scoped mention admission (`mentioned_app_admitted_in`) survives log compaction (#4443).
fn slim_desk_input(input: &goat2_contracts::InputAccepted) -> goat2_contracts::InputAccepted {
    let mut slim = crate::gate_log::slim_input(input);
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
        if bundle_id.is_empty() || super::approvals::is_excluded(bundle_id) {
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
            LogEvent::InputAccepted(input) if input.from == InputSource::User => {
                Some(LogEvent::InputAccepted(slim_desk_input(input)))
            }
            LogEvent::RunStarted(started) => {
                let mut started = started.clone();
                started.engine_ref = None;
                Some(LogEvent::RunStarted(started))
            }
            LogEvent::RequestOpened(opened) if is_desk_request(&opened.request_id) => Some(
                LogEvent::RequestOpened(crate::gate_log::slim_opened(opened)),
            ),
            LogEvent::RequestResolved(resolved) if is_desk_request(&resolved.request_id) => Some(
                LogEvent::RequestResolved(crate::gate_log::slim_resolved(resolved)),
            ),
            _ => None,
        }
    }

    /// The desk reads a finished run through an app's Always allow, its revokes, and any
    /// person-authored `@App`/`@Window` mentions (`always_allowed_in`, `always_allowed_apps_in`,
    /// `mentioned_app_admitted_in`, the revoke's next attempt). Per app key we keep: its last
    /// Always allow (request and resolution) when no revoke took effect after it, its last
    /// person-authored `@App`/`@Window` mention input when no revoke took effect after it, and its
    /// newest revoke request, whose attempt number the next revoke follows. Every other request of
    /// a finished run decides only for that run.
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
                        if !bundle_id.is_empty() && !super::approvals::is_excluded(bundle_id) {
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
        let mut keep: Vec<bool> = retirable.iter().map(|retirable| !*retirable).collect();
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
        // Any retained person-authored input (e.g. a multi-app prompt kept for another unrevoked
        // app, or a non-retirable failed/pending run input) that mentions an app revoked later MUST
        // also keep that app's latest `Withdrawn` revoke pair so compaction can never resurrect a
        // revoked `@App`/`@Window` mention.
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
        for (_, opened) in newest_revoke.values() {
            keep[*opened] = true;
        }
        keep
    }
}

/// Why a revoke or a list could not be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeskError {
    /// The host is gone (shutting down).
    Unavailable,
    NotFound,
    /// The log changed while the revoke was being written; nothing was written (retry).
    Conflict,
    Store(String),
}

mod approval;
mod attach;
mod ids;
mod log_reads;
mod open;
#[cfg(test)]
mod tests;

use attach::record_emergency_stop_on_host;
use ids::{
    ASK_PREFIX, REVOKED_PREFIX, approval_app, attempt_id, attempt_number, clamp_summary,
    is_attempt_of, revoked_app, valid_computer_use_app,
};
use log_reads::{RequestState, active_run_allowed_app, is_person_authored_input, request_state_in};

pub use ids::{
    foreground_request_id, open_permission_request, permission_request_id, request_id,
    resume_request_id, revoke_request_base,
};
pub use log_reads::{
    always_allowed_apps_in, always_allowed_in, answer_of, is_desk_request,
    mentioned_app_admitted_in, person_facing_thread, person_started_in,
};
