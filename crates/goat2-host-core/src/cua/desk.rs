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
    ComputerUseApp, LogEvent, RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome,
    RunId, ThreadId,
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
mod open;
#[cfg(test)]
mod tests;

use super::desk_log::{
    ASK_PREFIX, REVOKED_PREFIX, RequestState, active_run_allowed_app, attempt_id, attempt_number,
    clamp_summary, request_state_in, valid_computer_use_app,
};
use attach::record_emergency_stop_on_host;

// Moved to goat2-host-cua (PART_HOT W4 lane B1b); `crate::cua::desk::...` keeps resolving.
pub use super::desk_log::{
    CuaProvenanceHost, DeskEvents, DispatchedInputRef, RunInputProvenance, always_allowed_apps_in,
    always_allowed_in, answer_of, foreground_request_id, inspect_run_inputs_in, is_desk_request,
    is_dispatched_agent_input, is_full_access_cua_run_with_views, is_full_access_cua_thread,
    is_host_wake_input, is_person_cua_card, is_top_level_full_access_person_facing_thread,
    mentioned_app_admitted_in, open_permission_request, permission_request_id,
    person_card_base_for, person_facing_thread, person_started_in, request_id, resume_request_id,
    revoke_request_base, run_inputs_authorized_in,
};
pub(crate) use approval::is_full_access_cua_run;

/// Whether a person's computer use card ([is_person_cua_card]) left open by a run that has
/// ended is past its time: its `expiresAt`, else
/// [super::desk_log::PERSON_CARD_DEFAULT_TTL_MINUTES] after it
/// opened (`openedAt`, which the fold stamps on every open request from its log line); a card
/// with neither is due at once, as it was closed with its run before.
pub(crate) fn person_card_expired(
    opened: &RequestOpened,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    let parse = |t: &str| chrono::DateTime::parse_from_rfc3339(t).ok();
    if let Some(at) = opened.expires_at.as_deref() {
        return parse(at).is_none_or(|at| at <= now);
    }
    match opened.opened_at.as_deref() {
        Some(at) => parse(at).is_none_or(|at| {
            at + chrono::Duration::minutes(super::desk_log::PERSON_CARD_DEFAULT_TTL_MINUTES) <= now
        }),
        None => true,
    }
}

/// Whether `opened` is a person's computer use card left open by a run that is no longer
/// `active` on `thread`, and past its time ([person_card_expired]): the expiry sweep closes it.
pub(crate) fn person_card_due(
    thread: &ThreadId,
    opened: &RequestOpened,
    active: Option<&RunId>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    is_person_cua_card(thread, opened)
        && opened.run_id.as_ref() != active
        && person_card_expired(opened, now)
}
