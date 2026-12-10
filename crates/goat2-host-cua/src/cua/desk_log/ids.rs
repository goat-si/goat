//! The desk's request ids (one per thread, run and app, with numbered attempts) and the app
//! each approval or revoke request names.

use super::*;

/// The requests' common id: one per thread, run and app. Attempt n, opened after an earlier
/// attempt closed without a decision, is the id with _n appended.
pub fn request_id(thread: &ThreadId, run: &RunId, app: &str) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[
            thread.as_str(),
            "cua.app_approval",
            run.as_str(),
            &app_key(app)
        ])
    ))
}

/// Deterministic request id for a per-run whole-desktop foreground control approval (S1-12).
/// Never auto-inherited across runs.
pub fn foreground_request_id(thread: &ThreadId, run: &RunId) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[thread.as_str(), "cua.foreground_approval", run.as_str()])
    ))
}

/// The "Paused, you used the screen" request's id: one per thread, run and pause (the pause's
/// start, wall ms). The cua_ prefix makes the actor close it with its run like an approval.
pub fn resume_request_id(thread: &ThreadId, run: &RunId, paused_at: i64) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[
            thread.as_str(),
            "cua.screen_resume",
            run.as_str(),
            &paused_at.to_string()
        ])
    ))
}

/// The "allow computer use" request's id (G36): one per thread and run. Deterministic, so the
/// screen dispatcher derives the needs_human handoff from a call's thread and run when the
/// engine refuses computer_use_permission_pending (agreed with P3-S, no port change).
pub fn permission_request_id(thread: &ThreadId, run: &RunId) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[thread.as_str(), "cua.permissions", run.as_str()])
    ))
}

/// The allow-computer-use request currently open for `thread`'s `run` among `open` (the
/// thread's open requests, e.g. its fold): the base id or a later attempt `<base>_<n>` (an
/// Accept that left the grants missing closes an attempt and the next call opens n+1). The
/// screen dispatcher's needs_human handoff names this one (P3-S G36 review P2).
pub fn open_permission_request<'a>(
    open: impl IntoIterator<Item = &'a RequestId>,
    thread: &ThreadId,
    run: &RunId,
) -> Option<RequestId> {
    let base = permission_request_id(thread, run);
    open.into_iter()
        .filter_map(|id| {
            let rest = id.as_str().strip_prefix(base.as_str())?;
            let n = if rest.is_empty() {
                0
            } else {
                rest.strip_prefix('_')?.parse::<u32>().ok()?
            };
            Some((n, id))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, id)| id.clone())
}

pub fn attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

/// The attempt number `n` when `id` is `base` (0) or `<base>_<n>`.
pub fn attempt_number(id: &RequestId, base: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        rest.strip_prefix('_')?.parse().ok()
    }
}

/// Whether `id` is `base` or one of its attempts `<base>_<n>`.
pub fn is_attempt_of(id: &RequestId, base: &RequestId) -> bool {
    attempt_number(id, base).is_some()
}

/// The request a person's computer use card stands for in `run`: the run's foreground approval
/// or its approval of the card's app. `None` when `opened` is no such card (a permissions or
/// resume request, a code-cell approval, a revoke, anything not engine-origin).
pub fn person_card_base_for(
    thread: &ThreadId,
    opened: &goat2_contracts::RequestOpened,
    run: &RunId,
) -> Option<RequestId> {
    if opened.origin != Some(goat2_contracts::RequestOrigin::Engine)
        || opened.kind != goat2_contracts::RequestKind::Approval
        || opened.code_cell_approval.is_some()
    {
        return None;
    }
    let own_run = opened.run_id.as_ref()?;
    if is_attempt_of(&opened.request_id, &foreground_request_id(thread, own_run)) {
        return Some(foreground_request_id(thread, run));
    }
    let app = opened.computer_use_app.as_ref()?;
    is_attempt_of(&opened.request_id, &request_id(thread, own_run, &app.app))
        .then(|| request_id(thread, run, &app.app))
}

/// Whether `opened` is a person's computer use card (`computer_use.request` foreground or app
/// approval, any attempt). Owner 2026-12-10: such a card stays open after its run ends normally
/// (a report waking the thread or the asking turn ending never dismisses it); only the person's
/// answer, the person's Stop or its expiry closes it.
pub fn is_person_cua_card(thread: &ThreadId, opened: &goat2_contracts::RequestOpened) -> bool {
    opened
        .run_id
        .as_ref()
        .is_some_and(|run| person_card_base_for(thread, opened, run).is_some())
}

/// How long a person's computer use card that names no `expiresAt` stays open after its run
/// ended, counted from when it opened.
pub const PERSON_CARD_DEFAULT_TTL_MINUTES: i64 = 15;

/// The base id of a person's revokes of `app`'s Always allow in `thread`; revoke n is
/// `<base>_<n>`. A revoke is an engine-origin, runless Approval request opened and resolved
/// Withdrawn in one append (an audit row in the conversation); only the desk writes
/// engine-origin requests, so an agent cannot forge or remove one.
pub fn revoke_request_base(thread: &ThreadId, app: &str) -> RequestId {
    RequestId::new(format!(
        "cua_{}",
        crate::util::stable_id(&[thread.as_str(), "cua.app_revoke", &app_key(app)])
    ))
}

pub const ASK_PREFIX: &str = "Allow GOAT to use ";
pub const REVOKED_PREFIX: &str = "Always allow revoked: ";

/// Validates `app` against C5-47's `ComputerUseApp` wire constraints (trimmed, 1..=256 UTF-16
/// code units, single plain line). Fails closed if the app name cannot be represented on the wire.
pub fn valid_computer_use_app(app: &str) -> Option<ComputerUseApp> {
    let candidate = ComputerUseApp {
        app: app.trim().to_owned(),
    };
    serde_json::to_value(&candidate).ok()?;
    Some(candidate)
}

/// Clamps a needs-you request summary to the contract's char limit; the exact app identity travels
/// in `RequestOpened.computer_use_app`, never in the summary.
pub fn clamp_summary(summary: String) -> String {
    let max = goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS;
    if summary.chars().count() <= max {
        summary
    } else {
        summary.chars().take(max).collect()
    }
}

/// The app a desk approval request names: scanned strictly from the structured `computer_use_app`
/// field (never the clamped summary), accepted only when the request's id matches the desk's
/// deterministic id for that app and the app is not excluded.
pub fn approval_app(o: &RequestOpened, thread: &ThreadId) -> Option<String> {
    let run = o.run_id.as_ref()?;
    let app = o.computer_use_app.as_ref()?.app.as_str();
    if crate::cua::approvals::is_excluded(app) {
        return None;
    }
    is_attempt_of(&o.request_id, &request_id(thread, run, app)).then(|| app.to_owned())
}

/// The app a desk revoke audit record names: runless, scanned strictly from `computer_use_app`,
/// accepted only when the request's id matches `revoke_request_base(thread, app)`.
pub fn revoked_app(o: &RequestOpened, thread: &ThreadId) -> Option<String> {
    if o.run_id.is_some() {
        return None;
    }
    let app = o.computer_use_app.as_ref()?.app.as_str();
    is_attempt_of(&o.request_id, &revoke_request_base(thread, app)).then(|| app.to_owned())
}
