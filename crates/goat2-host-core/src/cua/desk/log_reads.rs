//! What the desk reads from a thread's log: always-allowed apps, person-started runs, mentioned
//! apps and each request's latest state.

use super::*;

/// The apps a person always-allowed in `thread` and has not revoked since, deduplicated by
/// driver key, each with the name the person approved, sorted by app name (C5-47 invariant).
/// Scans structured `RequestOpened.computer_use_app` (never the clamped summary); a `Withdrawn`
/// revoke supersedes earlier `AcceptForSession` for that app. At most 256 (C5-47's bound); the
/// oldest go first before sorting.
pub fn always_allowed_apps_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
) -> Vec<String> {
    let mut asked: std::collections::HashMap<RequestId, String> = Default::default();
    let mut revokes: std::collections::HashMap<RequestId, String> = Default::default();
    let mut allowed: Vec<(String, String)> = Vec::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                // Code-cell CUA approvals (`goat_run`) are strictly per-request and can never
                // escalate into session-wide `AlwaysAllow`.
                if o.code_cell_approval.is_none()
                    && let Some(app) = approval_app(o, thread)
                {
                    asked.insert(o.request_id.clone(), app);
                } else if let Some(app) = revoked_app(o, thread) {
                    revokes.insert(o.request_id.clone(), app);
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(app) = asked.remove(&r.request_id)
                    && r.outcome == RequestOutcome::AcceptForSession
                {
                    let key = app_key(&app);
                    allowed.retain(|(k, _)| *k != key);
                    allowed.push((key, app));
                } else if let Some(app) = revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                {
                    let key = app_key(&app);
                    allowed.retain(|(k, _)| *k != key);
                }
            }
            _ => {}
        }
    }
    let skip = allowed.len().saturating_sub(256);
    let mut apps: Vec<String> = allowed.into_iter().skip(skip).map(|(_, app)| app).collect();
    apps.sort();
    apps
}

/// Whether `card` is a thread a person talks to directly: a top-level person thread or a bot's
/// own thread (main or member), never a child, worker or a bot's channel conversation (those
/// have a parent). Owner 2026-12-06 (IMG_3251): a person who asks their bot for Computer Use is
/// treated like one asking on their own thread; whether a given run was the person's is
/// [person_started_in]'s question.
pub fn person_facing_thread(card: &ThreadCard) -> bool {
    card.parent.is_none() && matches!(card.kind, ThreadKind::User | ThreadKind::Bot)
}

/// Whether an `InputAccepted` event was authored directly by a person in the web/mobile UI.
pub(super) fn is_person_authored_input(i: &goat2_contracts::InputAccepted) -> bool {
    i.from == InputSource::User
        && i.kind.is_none()
        && i.created_by.as_ref().is_none_or(|a| *a == Actor::User)
        && i.sender_thread_id.is_none()
        && i.creation_source
            .as_ref()
            .is_none_or(|s| *s == CreationSource::Web || *s == CreationSource::Mobile)
}

/// Whether `run` of the thread `card` was started by a person (owner 2026-12-01: only such runs
/// inherit Always allow). Fails closed: the thread must be one a person talks to directly
/// ([person_facing_thread]), and every input in the run's run.started (at least one) must be an
/// input the person typed (InputSource::User, kind None, not created by an agent or the system,
/// not through MCP or a provider). A mixed batch containing any non-person input, or a run the
/// log does not show, is not person-started.
pub fn person_started_in<'a>(
    card: &ThreadCard,
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
) -> bool {
    if !person_facing_thread(card) {
        return false;
    }
    let mut person_inputs = std::collections::HashSet::new();
    let mut started = None;
    for event in events {
        match event {
            LogEvent::InputAccepted(i) if is_person_authored_input(i) => {
                person_inputs.insert(i.input_id.clone());
            }
            LogEvent::RunStarted(s) if s.run_id == *run => started = Some(s.input_ids.clone()),
            _ => {}
        }
    }
    started.is_some_and(|inputs| {
        !inputs.is_empty() && inputs.iter().all(|id| person_inputs.contains(id))
    })
}

/// Whether `events` (one thread's log) hold a person-authored `@App` or `@Window` mention naming
/// `app`, with no subsequent `Withdrawn` revoke of `app` on `thread` (#4443). Excluded apps,
/// non-person inputs (system/scheduled/agent/MCP), other apps, and other threads count for
/// nothing. Returns the canonical mentioned bundle id when admitted.
pub fn mentioned_app_admitted_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> Option<String> {
    if crate::cua::approvals::is_excluded(app) {
        return None;
    }
    let key = app_key(app);
    let mut revokes = std::collections::HashSet::new();
    let mut admitted: Option<String> = None;
    for event in events {
        match event {
            LogEvent::InputAccepted(i) if is_person_authored_input(i) => {
                for record in &i.context_records {
                    let bundle_id = match record {
                        goat2_contracts::ComposerContextRecord::App { app_bundle_id, .. }
                        | goat2_contracts::ComposerContextRecord::Window {
                            app_bundle_id, ..
                        } => app_bundle_id,
                        _ => continue,
                    };
                    if !bundle_id.is_empty()
                        && !crate::cua::approvals::is_excluded(bundle_id)
                        && app_key(bundle_id) == key
                    {
                        admitted = Some(bundle_id.clone());
                    }
                }
            }
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(found) = revoked_app(o, thread)
                    && app_key(&found) == key
                {
                    revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r)
                if revokes.remove(&r.request_id) && r.outcome == RequestOutcome::Withdrawn =>
            {
                admitted = None;
            }
            _ => {}
        }
    }
    admitted
}

/// Whether `events` (one thread's log) hold a person's Always allow for `app`: an engine-origin
/// approval request whose id is this thread's request_id for `app` in its run (any attempt) and
/// whose structured `computer_use_app` names `app`, resolved `AcceptForSession`, with no
/// `Withdrawn` revoke of `app` after it. Excluded apps, agent-origin requests, other apps, other
/// threads and every other outcome count for nothing.
pub fn always_allowed_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> bool {
    if crate::cua::approvals::is_excluded(app) {
        return false;
    }
    let key = app_key(app);
    let mut ours = std::collections::HashSet::new();
    let mut revokes = std::collections::HashSet::new();
    let mut allowed = false;
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if o.code_cell_approval.is_none()
                    && let Some(found) = approval_app(o, thread)
                    && app_key(&found) == key
                {
                    ours.insert(o.request_id.clone());
                } else if let Some(found) = revoked_app(o, thread)
                    && app_key(&found) == key
                {
                    revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if ours.remove(&r.request_id) && r.outcome == RequestOutcome::AcceptForSession {
                    allowed = true;
                } else if revokes.remove(&r.request_id) && r.outcome == RequestOutcome::Withdrawn {
                    allowed = false;
                }
            }
            _ => {}
        }
    }
    allowed
}

/// Whether a request is one of the desk's app approvals (any attempt); the actor closes them
/// with their run.
pub fn is_desk_request(id: &RequestId) -> bool {
    id.as_str().starts_with("cua_")
}

/// The person's approval outcome as an app answer; None decides nothing.
pub fn answer_of(outcome: &RequestOutcome) -> Option<AppAnswer> {
    match outcome {
        RequestOutcome::Accept => Some(AppAnswer::AllowOnce),
        RequestOutcome::AcceptForSession => Some(AppAnswer::AlwaysAllow),
        RequestOutcome::Decline => Some(AppAnswer::Deny),
        _ => None,
    }
}

/// The latest attempt's state for `base` in `events`. Only engine-origin approval requests count.
/// When `revoke_base` is given (app approvals), an engine-origin runless revoke resolved
/// `Withdrawn` after an `AllowOnce` or `AlwaysAllow` decision invalidates that decision (yielding
/// `ClosedAt(n)` so `answer` returns `None` and `ask` opens attempt `n + 1`). A `Deny` holds for
/// the rest of the run even after a revoke.
pub(super) fn request_state_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    base: &RequestId,
    revoke_base: Option<&RequestId>,
    accept_decides: bool,
) -> RequestState {
    let mut latest: Option<(u32, RequestState, bool)> = None;
    let mut open_revokes = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(n) = attempt_number(&o.request_id, base)
                    && latest.as_ref().is_none_or(|(m, _, _)| n >= *m)
                {
                    latest = Some((n, RequestState::Open, o.code_cell_approval.is_some()));
                } else if let Some(revoke) = revoke_base
                    && o.run_id.is_none()
                    && o.computer_use_app.is_some()
                    && is_attempt_of(&o.request_id, revoke)
                {
                    open_revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(n) = attempt_number(&r.request_id, base)
                    && let Some((_, _, is_code_cell)) = latest
                        .as_ref()
                        .filter(|(m, state, _)| *m == n && matches!(state, RequestState::Open))
                {
                    let is_code_cell = *is_code_cell;
                    // Disallow `AcceptForSession` escalation on `goat_run` code-cell approvals.
                    let decided = if is_code_cell && r.outcome == RequestOutcome::AcceptForSession {
                        None
                    } else {
                        answer_of(&r.outcome).filter(|a| accept_decides || *a == AppAnswer::Deny)
                    };
                    latest = Some((
                        n,
                        match decided {
                            Some(answer) => RequestState::Decided(answer),
                            None => RequestState::Closed,
                        },
                        is_code_cell,
                    ));
                } else if open_revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                    && let Some((
                        n,
                        RequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow),
                        is_code_cell,
                    )) = &latest
                {
                    latest = Some((*n, RequestState::Closed, *is_code_cell));
                }
            }
            _ => {}
        }
    }
    match latest {
        None => RequestState::None,
        Some((n, state, _)) => match state {
            RequestState::Closed => RequestState::ClosedAt(n),
            other => other,
        },
    }
}

/// If `run` currently has an unrevoked `AllowOnce` or `AlwaysAllow` decision for `app` in
/// `events`, returns the exact card-approved app name from that run's approval request. Used by
/// `revoke_at_cursor` so revoking a same-run `AllowOnce` (even without an earlier `AlwaysAllow`)
/// writes a durable `Withdrawn` revoke record instead of allowing `desk.answer()` to resurrect it.
pub(super) fn active_run_allowed_app<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    run: &RunId,
    app: &str,
) -> Option<String> {
    let base = request_id(thread, run, app);
    let revoke_base = revoke_request_base(thread, app);
    let mut latest_name: Option<(u32, String)> = None;
    let collected: Vec<&'a LogEvent> = events.into_iter().collect();
    if !matches!(
        request_state_in(collected.iter().copied(), &base, Some(&revoke_base), true),
        RequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow)
    ) {
        return None;
    }
    for event in collected {
        if let LogEvent::RequestOpened(o) = event
            && o.origin == Some(RequestOrigin::Engine)
            && o.kind == RequestKind::Approval
            && let Some(n) = attempt_number(&o.request_id, &base)
            && let Some(found) = approval_app(o, thread)
            && latest_name.as_ref().is_none_or(|(m, _)| n >= *m)
        {
            latest_name = Some((n, found));
        }
    }
    latest_name.map(|(_, name)| name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestState {
    None,
    Open,
    Decided(AppAnswer),
    Closed,
    /// The latest attempt (n) closed without a decision (or was invalidated by a revoke).
    ClosedAt(u32),
}
