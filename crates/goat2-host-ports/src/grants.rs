//! Pure grant standing and request-id helpers (moved from `goat2-host-core::grants`, host free).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use goat2_contracts::{
    InputSource, LogEvent, REQUEST_SECRET_DEFAULT_TIMEOUT_MS, RequestId, RequestKind,
    RequestOrigin, RequestOutcome, RunId, ThreadId,
};
use goat2_host_cua::gate_log::GRANT_REQUEST_PREFIX as PREFIX;

/// Whether a request is a grant request (any attempt); the actor closes them with their run.
pub use goat2_host_cua::gate_log::is_grant_request;

/// Default wait budget for an in-run person grant approval (matches `handoff.create`).
pub const DEFAULT_GRANT_WAIT: Duration = Duration::from_millis(REQUEST_SECRET_DEFAULT_TIMEOUT_MS);

/// A tool permission only a person grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Grant {
    TerminalRead,
    TerminalOperate,
}

impl Grant {
    /// v1's scope name.
    pub fn scope(self) -> &'static str {
        match self {
            Grant::TerminalRead => "terminal:read",
            Grant::TerminalOperate => "terminal:operate",
        }
    }

    /// The grants that satisfy this one: operate covers read.
    fn satisfied_by(self) -> &'static [Grant] {
        match self {
            Grant::TerminalRead => &[Grant::TerminalRead, Grant::TerminalOperate],
            Grant::TerminalOperate => &[Grant::TerminalOperate],
        }
    }
}

/// The request's id: one per thread, run and grant; attempt n (after an earlier one closed
/// without a decision) appends _n.
pub fn request_id(thread: &ThreadId, run: &RunId, grant: Grant) -> RequestId {
    RequestId::new(format!(
        "{PREFIX}{}",
        crate::util::stable_id(&[thread.as_str(), "grant", grant.scope(), run.as_str()])
    ))
}

/// Strictly single-call scope for a terminal grant opened inside a `goat_run` code cell
/// (`D-2026-12-01-R` §9.5 #3): approving applies ONLY to this exact `(lineage_id, step_index, fingerprint)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeCellGrantScope {
    pub lineage_id: String,
    pub step_index: u32,
    pub fingerprint: String,
}

impl CodeCellGrantScope {
    pub fn from_active(active: &crate::api::ActiveCodeCellCall) -> Self {
        Self {
            lineage_id: active.lineage_id.clone(),
            step_index: active.step_index,
            fingerprint: active.fingerprint.clone(),
        }
    }
}

/// Request id scoped strictly to one single `goat_run` cell call `(thread, run, scope, lineage_id, step_index, fingerprint)`.
pub fn code_cell_request_id(
    thread: &ThreadId,
    run: &RunId,
    grant: Grant,
    cell: &CodeCellGrantScope,
) -> RequestId {
    let scoped = format!(
        "{}:codecell:{}:{}:{}",
        grant.scope(),
        cell.lineage_id,
        cell.step_index,
        cell.fingerprint
    );
    RequestId::new(format!(
        "{PREFIX}{}",
        crate::util::stable_id(&[thread.as_str(), "grant", &scoped, run.as_str()])
    ))
}

pub fn attempt_of(base: &RequestId, id: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        let digits = rest.strip_prefix('_')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok().filter(|&n| n > 0)
    }
}

pub fn attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

/// Where a grant stands for one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    Allowed,
    Declined,
    /// This request is open for the person.
    Pending(RequestId),
    /// Nothing open or decided: ask with this id.
    Ask(RequestId),
}

/// The runs a person started in one thread's log (a run.started whose starting inputs all came
/// from a person; a run that coalesced a system/child input with a person's input does not count).
pub fn person_runs<'a>(events: impl IntoIterator<Item = &'a LogEvent>) -> HashSet<RunId> {
    let mut inputs = HashSet::new();
    let mut runs = HashSet::new();
    for event in events {
        match event {
            LogEvent::InputAccepted(input) if input.from == InputSource::User => {
                inputs.insert(input.input_id.clone());
            }
            LogEvent::RunStarted(started)
                if !started.input_ids.is_empty()
                    && started.input_ids.iter().all(|i| inputs.contains(i)) =>
            {
                runs.insert(started.run_id.clone());
            }
            _ => {}
        }
    }
    runs
}

/// The grant's standing for the run from one thread's log, in order.
pub fn standing_in(events: &[&LogEvent], thread: &ThreadId, run: &RunId, grant: Grant) -> Standing {
    standing_in_scoped(events, thread, run, grant, None)
}

/// The grant's standing from one thread's log, optionally restricted strictly to one `goat_run`
/// code-cell call `(lineage_id, step_index, fingerprint)` with `allow_session = false`.
pub fn standing_in_scoped(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    grant: Grant,
    cell_scope: Option<&CodeCellGrantScope>,
) -> Standing {
    if let Some(cell) = cell_scope {
        let base = code_cell_request_id(thread, run, grant, cell);
        let mut requests: HashSet<RequestId> = HashSet::new();
        let mut resolved_ids: HashSet<RequestId> = HashSet::new();
        let mut latest: Option<(u32, Standing)> = None;
        for event in events {
            match event {
                LogEvent::RequestOpened(opened)
                    if opened.origin == Some(RequestOrigin::Engine)
                        && opened.kind == RequestKind::Approval
                        && is_grant_request(&opened.request_id) =>
                {
                    if resolved_ids.contains(&opened.request_id) {
                        continue;
                    }
                    if let Some(n) = attempt_of(&base, &opened.request_id) {
                        requests.insert(opened.request_id.clone());
                        if latest.as_ref().is_none_or(|(m, _)| n > *m) {
                            latest = Some((n, Standing::Pending(opened.request_id.clone())));
                        }
                    }
                }
                LogEvent::RequestResolved(resolved) => {
                    if !requests.remove(&resolved.request_id) {
                        continue;
                    }
                    resolved_ids.insert(resolved.request_id.clone());
                    if let Some(n) = attempt_of(&base, &resolved.request_id)
                        && latest.as_ref().is_some_and(|(m, _)| *m == n)
                    {
                        // Strictly 1-call only (`allow_session = false`): only `Accept` allows.
                        let state = match resolved.outcome {
                            RequestOutcome::Accept => Standing::Allowed,
                            RequestOutcome::Decline => Standing::Declined,
                            _ => Standing::Ask(attempt_id(&base, n.saturating_add(1))),
                        };
                        latest = Some((n, state));
                    }
                }
                _ => {}
            }
        }
        return match latest {
            Some((_, state)) => state,
            None => Standing::Ask(base),
        };
    }

    let person = person_runs(events.iter().copied());
    // Open requests GOAT opened for a satisfying grant, by id: the run each was opened in.
    // Resolved ids are tracked so a duplicate open or late resolve cannot mutate a closed request.
    let mut requests: HashMap<RequestId, RunId> = HashMap::new();
    let mut resolved_ids: HashSet<RequestId> = HashSet::new();
    let mut always = false;
    // Per satisfying grant, this run's latest attempt and its state.
    let mut latest: HashMap<Grant, (u32, Standing)> = HashMap::new();
    let bases: Vec<(Grant, RequestId)> = grant
        .satisfied_by()
        .iter()
        .map(|g| (*g, request_id(thread, run, *g)))
        .collect();
    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && is_grant_request(&opened.request_id) =>
            {
                if resolved_ids.contains(&opened.request_id) {
                    continue;
                }
                let Some(opened_run) = &opened.run_id else {
                    continue;
                };
                if grant.satisfied_by().iter().any(|g| {
                    attempt_of(&request_id(thread, opened_run, *g), &opened.request_id).is_some()
                }) {
                    requests
                        .entry(opened.request_id.clone())
                        .or_insert_with(|| opened_run.clone());
                }
                for (g, base) in &bases {
                    if let Some(n) = attempt_of(base, &opened.request_id)
                        && latest.get(g).is_none_or(|(m, _)| n > *m)
                    {
                        latest.insert(*g, (n, Standing::Pending(opened.request_id.clone())));
                    }
                }
            }
            LogEvent::RequestResolved(resolved) => {
                let Some(opened_run) = requests.remove(&resolved.request_id) else {
                    continue;
                };
                resolved_ids.insert(resolved.request_id.clone());
                if resolved.outcome == RequestOutcome::AcceptForSession
                    && person.contains(&opened_run)
                {
                    always = true;
                }
                for (g, base) in &bases {
                    if let Some(n) = attempt_of(base, &resolved.request_id)
                        && latest.get(g).is_some_and(|(m, _)| *m == n)
                    {
                        let state = match resolved.outcome {
                            RequestOutcome::Accept | RequestOutcome::AcceptForSession => {
                                Standing::Allowed
                            }
                            RequestOutcome::Decline => Standing::Declined,
                            // Decides nothing: the next call asks again (attempt n+1).
                            _ => Standing::Ask(attempt_id(base, n.saturating_add(1))),
                        };
                        latest.insert(*g, (n, state));
                    }
                }
            }
            _ => {}
        }
    }
    if always && person.contains(run) {
        return Standing::Allowed;
    }
    if latest.values().any(|(_, s)| *s == Standing::Allowed) {
        return Standing::Allowed;
    }
    // The asked-for grant's own request decides the rest.
    match latest.remove(&grant) {
        Some((_, state)) => state,
        None => Standing::Ask(request_id(thread, run, grant)),
    }
}

/// Whether a person declined, in `run`, an engine approval request a gate would ask for: `base`
/// or a retry (`<base>_<n>`), a card with the fixed per-tool `summary` (so a new payload or
/// `clientRequestId` does not get around it), or a code-cell request for a tool path `cell_path`
/// accepts (cell requests record the tool path, not the scope). A full-access shortcut checks
/// this so a Decline given before the thread was raised to full-access stands for the run.
pub fn declined_in_run<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    base: &RequestId,
    summary: Option<&str>,
    cell_path: impl Fn(&str) -> bool,
) -> bool {
    declined_matching(events, run, |opened| {
        attempt_of(base, &opened.request_id).is_some()
            || summary.is_some_and(|s| opened.summary == s)
            || opened
                .code_cell_approval
                .as_ref()
                .is_some_and(|cell| cell_path(&cell.blocked_path))
    })
}

/// Whether a person declined any engine approval request in `run` (a cheap pre-check before a
/// full-log title match in [declined_in_run]).
pub fn run_declined_any_approval<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
) -> bool {
    declined_matching(events, run, |_| true)
}

fn declined_matching<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    matches: impl Fn(&goat2_contracts::RequestOpened) -> bool,
) -> bool {
    let mut asked = HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && opened.run_id.as_ref() == Some(run)
                    && matches(opened) =>
            {
                asked.insert(opened.request_id.clone());
            }
            LogEvent::RequestResolved(resolved)
                if resolved.outcome == RequestOutcome::Decline
                    && asked.contains(&resolved.request_id) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// The tool paths a terminal grant guards (code-cell approvals name the blocked path).
pub fn grant_guards_path(grant: Grant, path: &str) -> bool {
    let read = matches!(path, "terminal.list" | "terminal.read");
    match grant {
        Grant::TerminalRead => read,
        Grant::TerminalOperate => path.starts_with("terminal.") && !read,
    }
}

/// The thread left full-access (or entered Plan mode) while a full-access shortcut was checked.
pub fn mode_changed() -> crate::api::SurfaceResult {
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::Unavailable,
        "runtime_mode_changed",
        "The thread's runtime mode changed while this call was checked; nothing ran. Call again.",
        true,
    )
}
