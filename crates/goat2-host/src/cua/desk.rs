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
    LogEvent, RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RunId, ThreadId,
};

use super::approvals::AppAnswer;
use super::engine::ApprovalDesk;
use super::manifest::app_key;
use crate::core::Host;

/// The desk for the host it is attached to after the host opens (the engine is built first).
/// It holds the host weakly: the host owns the engine, which owns the desk (E2 review P3).
#[derive(Default)]
pub struct HostDesk {
    host: OnceLock<std::sync::Weak<crate::core::Inner>>,
}

impl HostDesk {
    pub fn attach(&self, host: &Host) {
        let _ = self.host.set(std::sync::Arc::downgrade(&host.inner));
    }
}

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

fn attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

/// Whether `events` (one thread's log) hold a person's Always allow for `app`: an engine-origin
/// approval request whose id is this thread's request_id for `app` in its run (any attempt),
/// resolved AcceptForSession. Agent-origin requests, other apps, other threads and every other
/// outcome count for nothing.
pub fn always_allowed_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> bool {
    let mut ours = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o) if o.origin == Some(RequestOrigin::Engine) => {
                if let Some(run) = &o.run_id {
                    let base = request_id(thread, run, app);
                    let id = o.request_id.as_str();
                    let attempt = id == base.as_str()
                        || id
                            .strip_prefix(base.as_str())
                            .and_then(|rest| rest.strip_prefix('_'))
                            .is_some_and(|n| n.parse::<u32>().is_ok());
                    if attempt {
                        ours.insert(o.request_id.clone());
                    }
                }
            }
            LogEvent::RequestResolved(r)
                if r.outcome == RequestOutcome::AcceptForSession
                    && ours.contains(&r.request_id) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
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

impl HostDesk {
    /// Opens the request `base` (or its next attempt after one closed undecided) in the thread's
    /// active run, once.
    async fn open(
        &self,
        thread: &ThreadId,
        run: &RunId,
        base: &RequestId,
        summary: String,
        context: String,
    ) -> Result<(), ()> {
        self.open_with(thread, run, base, summary, context, true)
            .await
    }

    async fn open_with(
        &self,
        thread: &ThreadId,
        run: &RunId,
        base: &RequestId,
        summary: String,
        context: String,
        accept_decides: bool,
    ) -> Result<(), ()> {
        let base = base.clone();
        let id = match self.state_with(thread, &base, accept_decides).await? {
            RequestState::Open | RequestState::Decided(_) => return Ok(()),
            RequestState::None | RequestState::Closed => attempt_id(&base, 0),
            RequestState::ClosedAt(n) => attempt_id(&base, n + 1),
        };
        let host = self.host().ok_or(())?;
        // Only for the thread's active run (E2 P3): a request opened after the run ended would
        // outlive it. Engine calls come from screen cells, which run under the thread's run
        // fence, and finish_run takes that fence before closing the run's desk requests, so the
        // run cannot end between this check and the append on that path; the fence is not taken
        // here (the cell holds it).
        if host
            .runtime_of(thread)
            .and_then(|rt| rt.active_run)
            .as_ref()
            != Some(run)
        {
            return Err(());
        }
        let opened = RequestOpened {
            computer_use_app: None,
            opened_at: None,
            request_id: id,
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary,
            context: Some(context),
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
        };
        host.append(thread, vec![LogEvent::RequestOpened(opened)])
            .map(|_| ())
            .map_err(|e| {
                tracing::warn!(target: "goat2_host::cua::desk", "app approval request not opened: {e}");
            })
    }

    fn host(&self) -> Option<Host> {
        let inner = self.host.get()?.upgrade()?;
        Some(Host { inner })
    }

    /// The latest attempt's state in the thread. Only a decision counts as an answer (a cancel,
    /// expiry or withdrawal decides nothing, whatever option it carries: 5a review P1); a closed
    /// attempt without one lets the next call open attempt n+1.
    async fn state(&self, thread: &ThreadId, base: &RequestId) -> Result<RequestState, ()> {
        self.state_with(thread, base, true).await
    }

    /// [HostDesk::state]; with `accept_decides` false an Accept closes the attempt without a
    /// decision (G36 permission request: "done, check again"; the next call asks again while the
    /// grants are still missing; H2+H3 review P2-1), and only a Decline decides.
    async fn state_with(
        &self,
        thread: &ThreadId,
        base: &RequestId,
        accept_decides: bool,
    ) -> Result<RequestState, ()> {
        let host = self.host().ok_or(())?;
        let thread = thread.clone();
        let base = base.clone();
        tokio::task::spawn_blocking(move || {
            let store = host.store();
            let lines = store.read_after(&thread, 0).map_err(|_| ())?;
            let mut latest: Option<(u32, RequestState)> = None;
            let attempt_of = |id: &RequestId| -> Option<u32> {
                let id = id.as_str();
                let rest = id.strip_prefix(base.as_str())?;
                if rest.is_empty() {
                    Some(0)
                } else {
                    rest.strip_prefix('_')?.parse().ok()
                }
            };
            for line in &lines {
                match &line.event {
                    LogEvent::RequestOpened(o) => {
                        if let Some(n) = attempt_of(&o.request_id)
                            && latest.as_ref().is_none_or(|(m, _)| n >= *m)
                        {
                            latest = Some((n, RequestState::Open));
                        }
                    }
                    LogEvent::RequestResolved(r) => {
                        if let Some(n) = attempt_of(&r.request_id)
                            && latest.as_ref().is_some_and(|(m, _)| *m == n)
                        {
                            let decided = answer_of(&r.outcome)
                                .filter(|a| accept_decides || *a == AppAnswer::Deny);
                            latest = Some((
                                n,
                                match decided {
                                    Some(answer) => RequestState::Decided(answer),
                                    None => RequestState::Closed,
                                },
                            ));
                        }
                    }
                    _ => {}
                }
            }
            Ok(match latest {
                None => RequestState::None,
                Some((n, state)) => match state {
                    RequestState::Closed => RequestState::ClosedAt(n),
                    other => other,
                },
            })
        })
        .await
        .map_err(|_| ())?
    }
}

enum RequestState {
    None,
    Open,
    Decided(AppAnswer),
    Closed,
    /// The latest attempt (n) closed without a decision.
    ClosedAt(u32),
}

#[async_trait]
impl ApprovalDesk for HostDesk {
    async fn ask(&self, thread: &ThreadId, run: &RunId, app: &str) -> Result<(), ()> {
        self.open(
            thread,
            run,
            &request_id(thread, run, app),
            format!("Allow GOAT to use {app}?"),
            format!(
                "GOAT's computer use wants to read and control {app} for this conversation. Approve: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run. Nothing is sent to {app} until you answer."
            ),
        )
        .await
    }

    async fn answer(&self, thread: &ThreadId, run: &RunId, app: &str) -> Option<AppAnswer> {
        match self.state(thread, &request_id(thread, run, app)).await {
            Ok(RequestState::Decided(answer)) => Some(answer),
            _ => None,
        }
    }

    /// Stop or the run's end: the thread has no active run (a host that is gone counts as none).
    async fn run_active(&self, thread: &ThreadId) -> bool {
        self.host()
            .and_then(|host| host.runtime_of(thread))
            .and_then(|rt| rt.active_run)
            .is_some()
    }

    async fn always_allowed(&self, thread: &ThreadId, app: &str) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        let thread = thread.clone();
        let app = app.to_owned();
        tokio::task::spawn_blocking(move || {
            let Ok(lines) = host.store().read_after(&thread, 0) else {
                return false;
            };
            always_allowed_in(lines.iter().map(|l| &l.event), &thread, &app)
        })
        .await
        .unwrap_or(false)
    }

    async fn ask_permissions(
        &self,
        thread: &ThreadId,
        run: &RunId,
        grantee: &str,
        missing: &[&'static str],
    ) -> Result<(), ()> {
        let names: Vec<&str> = missing
            .iter()
            .map(|m| match *m {
                "accessibility" => "Accessibility",
                _ => "Screen & System Audio Recording",
            })
            .collect();
        self.open_with(
            thread,
            run,
            &permission_request_id(thread, run),
            format!("Allow {grantee} to control apps"),
            format!(
                "GOAT's computer use needs {} for {grantee}. macOS shows its own prompt; or open System Settings > Privacy & Security > {}, turn on {grantee} (drag it into the list with + if it is not there). If it is already on but GOAT still asks, remove it with - and add it again (a rebuilt Dev helper is a new app to macOS). GOAT goes on by itself once it is allowed. Decline: no computer use in this run.",
                names.join(" and "),
                names.join(" and "),
            ),
            false,
        )
        .await
    }

    async fn permissions_declined(&self, thread: &ThreadId, run: &RunId) -> bool {
        matches!(
            self.state_with(thread, &permission_request_id(thread, run), false)
                .await,
            Ok(RequestState::Decided(AppAnswer::Deny))
        )
    }

    async fn close_permissions(&self, thread: &ThreadId, run: &RunId) {
        let base = permission_request_id(thread, run);
        let Some(host) = self.host() else {
            return;
        };
        // Only while it is still open, and only if nothing was written in between (a person's
        // Decline landing first must stand: H2+H3 review P2-2): the card cursor first, then the
        // fold's open requests, then an append that holds only at that cursor.
        let Some(card) = host.store().card(thread) else {
            return;
        };
        let cursor = crate::store::card_cursor(&card);
        let attempt = |id: &RequestId| {
            id.as_str() == base.as_str()
                || id
                    .as_str()
                    .strip_prefix(base.as_str())
                    .and_then(|rest| rest.strip_prefix('_'))
                    .is_some_and(|n| n.parse::<u32>().is_ok())
        };
        let Some(open) = host
            .store()
            .fold(thread)
            .and_then(|f| f.open_requests.into_iter().find(|r| attempt(&r.request_id)))
        else {
            return;
        };
        let resolved = goat2_contracts::RequestResolved {
            request_id: open.request_id,
            outcome: RequestOutcome::Withdrawn,
            option_id: None,
            text: Some("Computer use is allowed now.".into()),
            answers: None,
        };
        if let Err(e) = host.append_if(thread, &cursor, vec![LogEvent::RequestResolved(resolved)]) {
            tracing::warn!(target: "goat2_host::cua::desk", "permission request not closed: {e}");
        }
    }

    async fn ask_resume(&self, thread: &ThreadId, run: &RunId, paused_at: i64) -> Result<(), ()> {
        self.open(
            thread,
            run,
            &resume_request_id(thread, run, paused_at),
            "Paused, you used the screen".to_owned(),
            "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard. Approve to resume it (for every conversation using the screen); Decline keeps it paused.".to_owned(),
        )
        .await
    }

    /// Resume is the person's Approve (or Always allow) on that request; Decline keeps the pause.
    async fn resumed(&self, thread: &ThreadId, run: &RunId, paused_at: i64) -> bool {
        matches!(
            self.state(thread, &resume_request_id(thread, run, paused_at))
                .await,
            Ok(RequestState::Decided(
                AppAnswer::AllowOnce | AppAnswer::AlwaysAllow
            ))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(id: RequestId, run: &str, origin: RequestOrigin) -> LogEvent {
        LogEvent::RequestOpened(RequestOpened {
            computer_use_app: None,
            opened_at: None,
            request_id: id,
            run_id: Some(RunId::new(run)),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "s".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(origin),
            expires_at: None,
            secret: None,
            handoff: None,
        })
    }

    fn resolved(id: RequestId, outcome: RequestOutcome) -> LogEvent {
        LogEvent::RequestResolved(goat2_contracts::RequestResolved {
            request_id: id,
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })
    }

    /// 5f review P2: the log scan behind a persisted Always allow.
    #[test]
    fn only_a_persons_always_allow_on_this_threads_request_for_the_app_counts() {
        let t = ThreadId::new("t");
        let app = "com.apple.TextEdit";
        let id =
            |thread: &ThreadId, run: &str, app: &str| request_id(thread, &RunId::new(run), app);
        let check = |events: Vec<LogEvent>| always_allowed_in(events.iter(), &t, app);
        // The person's AcceptForSession in an earlier run, also on a later attempt.
        assert!(check(vec![
            opened(id(&t, "r1", app), "r1", RequestOrigin::Engine),
            resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
        ]));
        let second = RequestId::new(format!("{}_1", id(&t, "r1", app)));
        assert!(check(vec![
            opened(second.clone(), "r1", RequestOrigin::Engine),
            resolved(second, RequestOutcome::AcceptForSession),
        ]));
        // Any other outcome decides nothing lasting.
        for outcome in [
            RequestOutcome::Accept,
            RequestOutcome::Decline,
            RequestOutcome::Cancel,
            RequestOutcome::Withdrawn,
            RequestOutcome::AcceptAlways,
        ] {
            assert!(
                !check(vec![
                    opened(id(&t, "r1", app), "r1", RequestOrigin::Engine),
                    resolved(id(&t, "r1", app), outcome.clone()),
                ]),
                "{outcome:?}"
            );
        }
        // An agent-origin request with the same id, another app's, another thread's.
        assert!(!check(vec![
            opened(id(&t, "r1", app), "r1", RequestOrigin::Agent),
            resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
        ]));
        assert!(!check(vec![
            opened(id(&t, "r1", "com.apple.Notes"), "r1", RequestOrigin::Engine),
            resolved(
                id(&t, "r1", "com.apple.Notes"),
                RequestOutcome::AcceptForSession
            ),
        ]));
        let other = ThreadId::new("t2");
        assert!(!check(vec![
            opened(id(&other, "r1", app), "r1", RequestOrigin::Engine),
            resolved(id(&other, "r1", app), RequestOutcome::AcceptForSession),
        ]));
        // A resolution with no matching engine request, and a request opened under another run.
        assert!(!check(vec![resolved(
            id(&t, "r1", app),
            RequestOutcome::AcceptForSession
        )]));
        assert!(!check(vec![
            opened(id(&t, "r1", app), "r2", RequestOrigin::Engine),
            resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
        ]));
    }

    #[test]
    fn the_open_permission_request_is_its_latest_attempt() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        let base = permission_request_id(&t, &r);
        let later = RequestId::new(format!("{base}_2"));
        let other = permission_request_id(&t, &RunId::new("r2"));
        let unrelated = RequestId::new("ask_1");
        assert_eq!(open_permission_request([&base], &t, &r), Some(base.clone()));
        assert_eq!(
            open_permission_request([&other, &later, &unrelated], &t, &r),
            Some(later)
        );
        assert_eq!(open_permission_request([&other, &unrelated], &t, &r), None);
        let forged = RequestId::new(format!("{base}_x"));
        assert_eq!(open_permission_request([&forged], &t, &r), None);
    }

    #[test]
    fn one_permission_request_per_thread_and_run() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        let id = permission_request_id(&t, &r);
        assert!(is_desk_request(&id));
        assert_eq!(id, permission_request_id(&t, &r));
        assert_ne!(id, permission_request_id(&t, &RunId::new("r2")));
        assert_ne!(id, permission_request_id(&ThreadId::new("t2"), &r));
        assert_ne!(id, request_id(&t, &r, "cua.permissions"));
    }

    #[test]
    fn one_resume_request_per_thread_run_and_pause() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        let id = resume_request_id(&t, &r, 1_000);
        assert!(is_desk_request(&id), "closed with its run like an approval");
        assert_eq!(id, resume_request_id(&t, &r, 1_000));
        assert_ne!(id, resume_request_id(&t, &r, 2_000));
        assert_ne!(id, resume_request_id(&t, &RunId::new("r2"), 1_000));
        assert_ne!(id, request_id(&t, &r, "1000"));
    }

    #[test]
    fn one_request_per_thread_run_and_app() {
        let t = ThreadId::new("t");
        let r = RunId::new("r");
        assert_eq!(
            request_id(&t, &r, "com.apple.TextEdit"),
            request_id(&t, &r, "com.apple.TextEdit")
        );
        assert_ne!(
            request_id(&t, &r, "com.apple.TextEdit"),
            request_id(&t, &RunId::new("r2"), "com.apple.TextEdit")
        );
        assert_ne!(
            request_id(&t, &r, "com.apple.TextEdit"),
            request_id(&t, &r, "com.apple.Keynote")
        );
    }

    #[test]
    fn attempts_follow_the_first_request() {
        let base = request_id(&ThreadId::new("t"), &RunId::new("r"), "Keynote");
        assert_eq!(attempt_id(&base, 0), base);
        assert_eq!(attempt_id(&base, 2).as_str(), format!("{base}_2"));
    }

    #[test]
    fn only_a_persons_three_approval_outcomes_decide() {
        assert_eq!(
            answer_of(&RequestOutcome::Accept),
            Some(AppAnswer::AllowOnce)
        );
        assert_eq!(
            answer_of(&RequestOutcome::AcceptForSession),
            Some(AppAnswer::AlwaysAllow)
        );
        assert_eq!(answer_of(&RequestOutcome::Decline), Some(AppAnswer::Deny));
        for other in [
            RequestOutcome::Cancel,
            RequestOutcome::Withdrawn,
            RequestOutcome::Expired,
            RequestOutcome::Decided,
            RequestOutcome::AcceptAlways,
        ] {
            assert_eq!(answer_of(&other), None, "{other:?}");
        }
    }

    #[test]
    fn the_request_is_one_only_a_person_answers() {
        assert!(crate::bot::decisions::human_required(
            &RequestKind::Approval
        ));
    }
}
