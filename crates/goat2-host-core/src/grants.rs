//! A person's grants for an agent's tools (`terminal.*`).
//!
//! - Outside `RuntimeMode::FullAccess`, `terminal:read` asks on the needs-you card
//!   (`RequestKind::Approval`, `RequestOrigin::Engine`) so only a person can answer it
//!   (`bot::decisions::human_required`), and `terminal:operate` is refused (`capability_denied`).
//! - Inside `RuntimeMode::FullAccess`, a run the person stands behind ([full_access_person_run]:
//!   not Plan mode, inputs traced to a person as for full-access computer use) runs `terminal.*`
//!   without an approval card, while still enforcing live-run fencing, non-archived thread
//!   checks, signed handle and opener ownership isolation, and any explicit `Decline` already
//!   recorded in the current run ([declined_in_run]). Other full-access runs (scheduled,
//!   unattended wakes, untrusted bots, unverified agent dispatches) ask as before.
//! - Approve (Accept) allows this run only. Always allow (AcceptForSession) allows every later
//!   run of this thread until revoked, but only a person-started run may give or use it: in a run
//!   no person started (a bot's, a child's, a scheduled one), it counts for that run only.
//! - Decline refuses for this run; cancel, withdrawal and the run's end decide nothing, and the
//!   run's end closes an open request (core/actor.rs finish_run).
//! - terminal:operate requires full-access mode (v1 :127-136) and covers terminal:read.
//!
//! GOAT 2 has no per-project Agent tools setting (v1 agentTerminalAccess) and no thread
//! interaction mode yet, so neither is checked; revocation comes with its contract slice.

use std::time::Duration;

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, ItemId, LogEvent, ProviderRequestKind, RequestId,
    RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RunId, RuntimeMode, ThreadId,
    TurnItem, TurnItemBody, TurnItemStatus,
};
use tokio::sync::broadcast::error::RecvError;

use crate::api::{Caller, ErrorCode, Handoff, NextCall, SurfaceResult};
use crate::core::Host;

use goat2_host_ports::grants::person_runs;
pub use goat2_host_ports::grants::{
    CodeCellGrantScope, DEFAULT_GRANT_WAIT, Grant, Standing, code_cell_request_id,
    is_grant_request, request_id, standing_in, standing_in_scoped,
};

/// Whether `caller`'s run may skip a person-approval card that `RuntimeMode::FullAccess` lifts
/// (owner 2026-12-18): the thread runs in full-access and is not in Plan mode, and the run's
/// inputs trace back to a person under the same rule as full-access computer use
/// ([crate::cua::desk::is_full_access_cua_run]). Scheduled runs, unattended host wakes, untrusted
/// bots and agent-dispatched inputs (a Pen 2 peer launch included) with no person's full-access
/// run behind them do not qualify, so they keep their approval card.
pub async fn full_access_person_run(host: &Host, caller: &Caller) -> bool {
    // The mode is read again after the (slow) provenance walk, so a downgrade or a switch to Plan
    // mode that lands during it refuses the shortcut.
    full_access_mode_now(host, &caller.thread_id)
        && crate::cua::desk::is_full_access_cua_run(host, &caller.thread_id, &caller.run_id).await
        && full_access_mode_now(host, &caller.thread_id)
}

/// The thread is in full-access and not in Plan mode right now (re-read after slow checks, so a
/// downgrade that lands during them still refuses the call).
pub fn full_access_mode_now(host: &Host, thread: &ThreadId) -> bool {
    host.store()
        .card(thread)
        .is_some_and(|card| card.engine.runtime_mode == RuntimeMode::FullAccess)
        && !host.is_thread_in_plan_mode(thread)
}

/// Whether a person declined, in `run`, an engine approval request a gate would ask for: one
/// whose id is `base` or one of its retries (`<base>_<n>`), one whose card carried `summary`
/// (each gate's card title is fixed per tool, so a Decline holds for that tool even when the
/// agent changes the payload or `clientRequestId`), or one opened inside a `goat_run` code cell
/// for a tool path `cell_path` accepts (cell requests record the tool path, not the exact
/// scope). A full-access shortcut checks this so a Decline given before the thread was raised to
/// full-access still stands for that tool for the rest of the run.
pub fn declined_in_run<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    base: &RequestId,
    summary: Option<&str>,
    cell_path: impl Fn(&str) -> bool,
) -> bool {
    let is_attempt = |id: &RequestId| {
        id.as_str().strip_prefix(base.as_str()).is_some_and(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix('_')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    let mut asked = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && opened.run_id.as_ref() == Some(run)
                    && (is_attempt(&opened.request_id)
                        || summary.is_some_and(|s| opened.summary == s)
                        || opened
                            .code_cell_approval
                            .as_ref()
                            .is_some_and(|cell| cell_path(&cell.blocked_path))) =>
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

/// Whether a person declined any engine approval request in `run` (a cheap pre-check before a
/// full-log title match in [declined_in_run]).
pub fn run_declined_any_approval<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
) -> bool {
    let mut asked = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && opened.run_id.as_ref() == Some(run) =>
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
fn grant_guards_path(grant: Grant, path: &str) -> bool {
    match grant {
        Grant::TerminalRead => matches!(path, "terminal.list" | "terminal.read"),
        Grant::TerminalOperate => {
            path.starts_with("terminal.") && !matches!(path, "terminal.list" | "terminal.read")
        }
    }
}

impl Host {
    /// Ok when a person granted the grant to the caller's run, or Always allow holds. When no
    /// decision exists yet, opens a person-only approval card on the needs-you dock and waits
    /// event-driven (parking the run slot) until the person answers, the run ends, or
    /// [DEFAULT_GRANT_WAIT] elapses. Otherwise returns the refusal before anything ran:
    /// `no_active_run` (run ended, stopped, fenced, host shutting down, or stale process
    /// generation), `capability_denied` (declined, dismissed, archived/missing thread, or operate
    /// outside full-access mode), or `needs_human` if the wait timed out while still pending.
    #[allow(clippy::result_large_err)]
    pub async fn require_grant(
        &self,
        caller: &Caller,
        grant: Grant,
        path: &str,
    ) -> Result<(), SurfaceResult> {
        self.require_grant_with_timeout(caller, grant, path, DEFAULT_GRANT_WAIT)
            .await
    }

    /// [Host::require_grant] with an explicit wait budget (`Duration::ZERO` returns `needs_human`
    /// immediately after opening/finding the pending dock request).
    #[allow(clippy::result_large_err)]
    pub async fn require_grant_with_timeout(
        &self,
        caller: &Caller,
        grant: Grant,
        path: &str,
        wait_timeout: Duration,
    ) -> Result<(), SurfaceResult> {
        // Capture task-local Code Mode call context BEFORE spawning blocking work so concurrent
        // outer calls never inherit it and parallel reads see their own exact call metadata.
        let active_code_cell = crate::mcp::code_run::current_active_code_cell();
        let cell_scope = active_code_cell
            .as_ref()
            .map(CodeCellGrantScope::from_active);

        // Subscribe BEFORE checking/opening so a person's click or a run end right after append
        // can never be missed.
        let mut wake_rx = self.subscribe_secret_events();

        // Hold the thread's run fence across the live-run check, log scan and request append:
        // two calls of one run serialize per thread, and finish_run / end_unstarted_run cannot
        // end the run between the check and the append (which would orphan an open request).
        let fenced = self.fence_lock(&caller.thread_id).lock_owned().await;
        let runtime_mode = self.check_grant_preconditions(caller, grant)?;
        if runtime_mode == RuntimeMode::FullAccess && full_access_person_run(self, caller).await {
            // A full-access run the person stands behind runs terminal.* without an approval
            // card, unless the person declined this grant earlier in the run (for example
            // before raising the thread to full-access).
            let host = self.clone();
            let thread = caller.thread_id.clone();
            let run = caller.run_id.clone();
            let is_declined = tokio::task::spawn_blocking(move || {
                let _fenced = fenced;
                let base = request_id(&thread, &run, grant);
                host.inner
                    .gate_logs
                    .with_events(host.inner.store.as_ref(), &thread, |events| {
                        declined_in_run(events.iter().copied(), &run, &base, None, |path| {
                            grant_guards_path(grant, path)
                        })
                    })
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
            if is_declined {
                return Err(declined(grant));
            }
            if !full_access_mode_now(self, &caller.thread_id) {
                return Err(mode_changed());
            }
            return Ok(());
        }
        let host = self.clone();
        let thread = caller.thread_id.clone();
        let run = caller.run_id.clone();
        let active_for_open = active_code_cell.clone();
        let standing = tokio::task::spawn_blocking(move || {
            let _fenced = fenced;
            host.grant_standing_or_ask(&thread, &run, grant, active_for_open.as_ref())
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;

        let pending_id = match standing {
            Standing::Allowed => return Ok(()),
            Standing::Declined => return Err(declined(grant)),
            Standing::Pending(id) | Standing::Ask(id) => id,
        };

        // Inside a `goat_run` code cell, return `NeedsHuman` immediately so the cell aborts
        // cleanly and journals progress rather than blocking until the cell wall-clock expires.
        if wait_timeout.is_zero() || active_code_cell.is_some() {
            return Err(needs_human(&pending_id, grant, path));
        }

        // Wait event-driven (zero polling/sleeps) while lending the run slot so other threads can
        // progress while waiting for the person to click Approve / Always allow / Decline.
        let _parked = self.park_caller(caller);
        let wait_result = tokio::time::timeout(wait_timeout, async {
            loop {
                self.check_grant_preconditions(caller, grant)?;
                let host = self.clone();
                let thread = caller.thread_id.clone();
                let run = caller.run_id.clone();
                let scope_for_loop = cell_scope.clone();
                let current = tokio::task::spawn_blocking(move || {
                    host.inner
                        .gate_logs
                        .with_events(host.inner.store.as_ref(), &thread, |events| {
                            standing_in_scoped(
                                events,
                                &thread,
                                &run,
                                grant,
                                scope_for_loop.as_ref(),
                            )
                        })
                        .map_err(|_| ())
                })
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;

                match current {
                    Standing::Allowed => {
                        // Re-check preconditions right before granting so a mode downgrade,
                        // archive or run stop racing the read never slips through.
                        self.check_grant_preconditions(caller, grant)?;
                        return Ok(());
                    }
                    Standing::Declined => return Err(declined(grant)),
                    Standing::Ask(_) => {
                        // The request closed without a decision (e.g. Cancel/Dismiss) while the
                        // run is still active: fail closed so nothing runs; a later call in this
                        // run will ask again as attempt n+1.
                        return Err(denied(format!(
                            "The {} approval request was dismissed without a decision; nothing ran. Call again if you still need it.",
                            grant.scope()
                        )));
                    }
                    Standing::Pending(_) => loop {
                        match wake_rx.recv().await {
                            Ok(Some(tid)) if tid == caller.thread_id => break,
                            Ok(Some(_)) => continue,
                            Ok(None) | Err(RecvError::Closed) => return Err(no_active_run()),
                            Err(RecvError::Lagged(_)) => break,
                        }
                    },
                }
            }
        })
        .await;

        match wait_result {
            Ok(outcome) => outcome,
            Err(_elapsed) => {
                self.check_grant_preconditions(caller, grant)?;
                Err(needs_human(&pending_id, grant, path))
            }
        }
    }

    /// The caller's run is still the thread's live run (also the control and scheduled task gates).
    pub fn caller_live(&self, caller: &Caller) -> bool {
        !self.is_shutting_down()
            && self.runtime_of(&caller.thread_id).is_some_and(|rt| {
                rt.active_run.as_ref() == Some(&caller.run_id)
                    && rt.process_generation == caller.process_generation
                    && !rt.stopping
                    && rt.fenced.is_none()
            })
    }

    #[allow(clippy::result_large_err)]
    fn check_grant_preconditions(
        &self,
        caller: &Caller,
        grant: Grant,
    ) -> Result<RuntimeMode, SurfaceResult> {
        if !self.caller_live(caller) {
            return Err(no_active_run());
        }
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return Err(denied("The calling thread is missing.".to_owned()));
        };
        if card.archived_at.is_some() {
            // v1 AgentWorkspaceTerminalAccess.ts:99-103.
            return Err(denied("The calling thread is archived.".to_owned()));
        }
        if grant == Grant::TerminalOperate && self.is_thread_in_plan_mode(&caller.thread_id) {
            return Err(denied(
                "Terminal operations are unavailable in Plan mode.".to_owned(),
            ));
        }
        if grant == Grant::TerminalOperate && card.engine.runtime_mode != RuntimeMode::FullAccess {
            // v1 AgentWorkspaceTerminalAccess.ts:127-136.
            return Err(denied(
                "Terminal operations require full access mode.".to_owned(),
            ));
        }
        Ok(card.engine.runtime_mode)
    }

    /// The standing from the thread's log; when nothing is open or decided, opens the request
    /// for the person under the caller's held run fence and answers Pending.
    pub(crate) fn grant_standing_or_ask(
        &self,
        thread: &ThreadId,
        run: &RunId,
        grant: Grant,
        active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
    ) -> Result<Standing, ()> {
        let cell_scope = active_code_cell.map(CodeCellGrantScope::from_active);
        let (standing, person_run) = self
            .inner
            .gate_logs
            .with_events(self.inner.store.as_ref(), thread, |events| {
                (
                    standing_in_scoped(events, thread, run, grant, cell_scope.as_ref()),
                    person_runs(events.iter().copied()).contains(run),
                )
            })
            .map_err(|_| ())?;
        let Standing::Ask(id) = standing else {
            return Ok(standing);
        };
        let (summary, context) = match grant {
            Grant::TerminalRead => (
                "Allow this agent to read terminals?",
                "The agent wants to list this thread's terminals and read their output.",
            ),
            Grant::TerminalOperate => (
                "Allow this agent to operate terminals?",
                "The agent wants to open terminals in this thread and type, clear, restart or close them. This also lets it read them.",
            ),
        };
        let code_cell_approval = active_code_cell
            .map(|ctx| Box::new(self.code_cell_approval_for_request(thread, &id, ctx)));
        let offer_session = person_run && code_cell_approval.is_none();
        let choices = if offer_session {
            "Approve: this run only. Always allow: this thread from now on, in runs a person starts, until revoked. Decline: not in this run."
        } else if code_cell_approval.is_some() {
            "Approve: this exact single call only. Decline: not in this run."
        } else {
            "No person started this run, so an approval counts for this run only. Decline: not in this run."
        };
        let reason = format!("{context} {choices}");
        let mut options = vec![ApprovalOption {
            decision: ApprovalDecision::Accept,
            label: "Approve".to_owned(),
            warning: None,
        }];
        if offer_session {
            options.push(ApprovalOption {
                decision: ApprovalDecision::AcceptForSession,
                label: "Always allow".to_owned(),
                warning: None,
            });
        }
        options.push(ApprovalOption {
            decision: ApprovalDecision::Decline,
            label: "Decline".to_owned(),
            warning: None,
        });
        let now = crate::util::now_rfc3339();
        // Carry the approval_request TurnItem directly on RequestOpened (leaving item_id None so
        // actor::resolve_request does not treat it as a stopped-engine item): the needs-you dock
        // reads RequestOpened.item to render live Approve / Always allow / Decline controls.
        let item = TurnItem {
            id: ItemId::new(id.to_string()),
            thread_id: thread.clone(),
            run_id: Some(run.clone()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Waiting,
            title: Some(summary.to_owned()),
            started_at: Some(now.clone()),
            completed_at: None,
            updated_at: now,
            body: TurnItemBody::ApprovalRequest {
                request_id: id.clone(),
                request_kind: ProviderRequestKind::Permission,
                prompt: Some(summary.to_owned()),
                reason: Some(reason.clone()),
                options: Some(options),
            },
        };
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: id.clone(),
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary: summary.to_owned(),
            context: Some(reason),
            options: None,
            recommended: None,
            item: Some(Box::new(item)),
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval,
        };
        self.append(thread, vec![LogEvent::RequestOpened(opened)])
            .map_err(
                |e| tracing::warn!(target: "goat2_host::grants", "grant request not opened: {e}"),
            )?;
        Ok(Standing::Pending(id))
    }
}

fn denied(message: String) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "capability_denied",
        message,
        false,
    )
}

fn declined(grant: Grant) -> SurfaceResult {
    denied(format!(
        "A person declined {} for this run. Ask again in a later run.",
        grant.scope()
    ))
}

fn no_active_run() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "no_active_run",
        "the calling run has ended, so nothing was written",
        false,
    )
}

fn needs_human(id: &RequestId, grant: Grant, path: &str) -> SurfaceResult {
    SurfaceResult::NeedsHuman {
        handoff: Handoff {
            handoff_id: id.to_string(),
            approval: None,
            kind: "approval".to_owned(),
            title: format!(
                "This needs a person's {} approval. GOAT asked them on the needs-you card; call again once they answer.",
                grant.scope()
            ),
            state: "pending".to_owned(),
            expires_at: None,
            target_path: path.to_owned(),
        },
        next: Some(NextCall {
            after: "approval".to_owned(),
            path: path.to_owned(),
            args: None,
        }),
        cell_abort: None,
    }
}

fn unavailable() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "unavailable",
        "The grant could not be checked; nothing ran. Try again.",
        true,
    )
}

/// The thread left full-access (or entered Plan mode) while the shortcut was being checked.
pub fn mode_changed() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "runtime_mode_changed",
        "The thread's runtime mode changed while this call was checked; nothing ran. Call again.",
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{InputId, InputSource, RequestResolved, RunStarted};
    use goat2_host_ports::grants::{attempt_id, attempt_of};

    fn input(id: &str, from: InputSource) -> LogEvent {
        LogEvent::InputAccepted(
            serde_json::from_value(serde_json::json!({
                "inputId": id,
                "from": from,
                "mode": "followup",
                "text": "x",
                "clientRequestId": id,
            }))
            .unwrap(),
        )
    }
    fn started(id: &str, input: &str) -> LogEvent {
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(id.to_owned()),
            input_ids: vec![InputId::new(input.to_owned())],
            generation: 1,
            engine_ref: None,
        })
    }
    fn opened(id: &RequestId, run: &str, origin: RequestOrigin) -> LogEvent {
        LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: id.clone(),
            run_id: Some(RunId::new(run.to_owned())),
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
            code_cell_approval: None,
        })
    }
    fn resolved(id: &RequestId, outcome: RequestOutcome) -> LogEvent {
        LogEvent::RequestResolved(RequestResolved {
            request_id: id.clone(),
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })
    }
    fn stand(log: &[LogEvent], t: &ThreadId, run: &RunId, grant: Grant) -> Standing {
        let events: Vec<&LogEvent> = log.iter().collect();
        standing_in(&events, t, run, grant)
    }
    fn rid(id: &str) -> RunId {
        RunId::new(id.to_owned())
    }

    #[test]
    fn declined_in_run_matches_scope_attempts_and_code_cell_paths_of_that_run_only() {
        let t = ThreadId::new("thr_a".to_owned());
        let r1 = rid("r1");
        let base = request_id(&t, &r1, Grant::TerminalRead);
        let read_path = |p: &str| grant_guards_path(Grant::TerminalRead, p);
        let declined = |log: &[LogEvent], run: &RunId| {
            declined_in_run(
                log.iter(),
                run,
                &request_id(&t, run, Grant::TerminalRead),
                None,
                read_path,
            )
        };

        // Nothing asked, or asked and approved: no Decline.
        let mut log = vec![opened(&base, "r1", RequestOrigin::Engine)];
        assert!(!declined(&log, &r1));
        log.push(resolved(&base, RequestOutcome::Accept));
        assert!(!declined(&log, &r1));

        // A retry attempt of the same scope declined in r1 counts for r1 only.
        let retry = attempt_id(&base, 2);
        log.extend([
            opened(&retry, "r1", RequestOrigin::Engine),
            resolved(&retry, RequestOutcome::Decline),
        ]);
        assert!(declined(&log, &r1));
        assert!(!declined(&log, &rid("r2")));

        // A code-cell request (its own id) declined for a guarded path counts; one for another
        // tool, an agent-opened request, or a dismissal does not.
        let cell = |id: &str, path: &str, run: &str, origin: RequestOrigin| {
            let LogEvent::RequestOpened(mut o) =
                opened(&RequestId::new(id.to_owned()), run, origin)
            else {
                unreachable!()
            };
            o.code_cell_approval = Some(Box::new(
                serde_json::from_value(serde_json::json!({
                    "cellId": "cell_1",
                    "lineageId": "lin_1",
                    "blockedStep": 1,
                    "blockedPath": path,
                }))
                .unwrap(),
            ));
            LogEvent::RequestOpened(o)
        };
        let r3 = rid("r3");
        let other_tool = vec![
            cell("grant_c1", "terminal.write", "r3", RequestOrigin::Engine),
            resolved(
                &RequestId::new("grant_c1".to_owned()),
                RequestOutcome::Decline,
            ),
            cell("grant_c2", "terminal.read", "r3", RequestOrigin::Agent),
            resolved(
                &RequestId::new("grant_c2".to_owned()),
                RequestOutcome::Decline,
            ),
            cell("grant_c3", "terminal.list", "r3", RequestOrigin::Engine),
            resolved(
                &RequestId::new("grant_c3".to_owned()),
                RequestOutcome::Cancel,
            ),
        ];
        assert!(!declined(&other_tool, &r3));
        let in_cell = vec![
            cell("grant_c4", "terminal.list", "r3", RequestOrigin::Engine),
            resolved(
                &RequestId::new("grant_c4".to_owned()),
                RequestOutcome::Decline,
            ),
        ];
        assert!(declined(&in_cell, &r3));

        // A Decline of the same tool's card (same fixed summary, other id: the agent changed the
        // payload or clientRequestId) counts when the gate passes its summary.
        let r4 = rid("r4");
        let other_id = RequestId::new("grant_other".to_owned());
        let by_summary = [
            opened(&other_id, "r4", RequestOrigin::Engine),
            resolved(&other_id, RequestOutcome::Decline),
        ];
        let base4 = request_id(&t, &r4, Grant::TerminalRead);
        assert!(declined_in_run(
            by_summary.iter(),
            &r4,
            &base4,
            Some("s"),
            read_path
        ));
        assert!(!declined_in_run(
            by_summary.iter(),
            &r4,
            &base4,
            Some("other"),
            read_path
        ));
        assert!(!declined_in_run(
            by_summary.iter(),
            &r4,
            &base4,
            None,
            read_path
        ));
    }

    #[test]
    fn approve_is_this_run_only_and_always_allow_holds_for_person_runs() {
        let t = ThreadId::new("thr_a".to_owned());
        let read = Grant::TerminalRead;
        let q1 = request_id(&t, &rid("r1"), read);
        let mut log = vec![input("i1", InputSource::User), started("r1", "i1")];
        assert_eq!(stand(&log, &t, &rid("r1"), read), Standing::Ask(q1.clone()));
        log.push(opened(&q1, "r1", RequestOrigin::Engine));
        assert_eq!(
            stand(&log, &t, &rid("r1"), read),
            Standing::Pending(q1.clone())
        );
        log.push(resolved(&q1, RequestOutcome::Accept));
        assert_eq!(stand(&log, &t, &rid("r1"), read), Standing::Allowed);
        // Approve held for r1 only.
        log.extend([input("i2", InputSource::User), started("r2", "i2")]);
        let q2 = request_id(&t, &rid("r2"), read);
        assert_eq!(stand(&log, &t, &rid("r2"), read), Standing::Ask(q2.clone()));
        // Always allow given in a person-started run holds for later person runs, not for a run
        // no person started.
        log.extend([
            opened(&q2, "r2", RequestOrigin::Engine),
            resolved(&q2, RequestOutcome::AcceptForSession),
            input("i3", InputSource::System),
            started("r3", "i3"),
            input("i4", InputSource::User),
            started("r4", "i4"),
        ]);
        assert_eq!(stand(&log, &t, &rid("r4"), read), Standing::Allowed);
        assert_eq!(
            stand(&log, &t, &rid("r3"), read),
            Standing::Ask(request_id(&t, &rid("r3"), read))
        );
    }

    #[test]
    fn always_allow_given_in_a_run_no_person_started_is_that_run_only() {
        let t = ThreadId::new("thr_b".to_owned());
        let op = Grant::TerminalOperate;
        let q1 = request_id(&t, &rid("r1"), op);
        let log = vec![
            input("i1", InputSource::System),
            started("r1", "i1"),
            opened(&q1, "r1", RequestOrigin::Engine),
            resolved(&q1, RequestOutcome::AcceptForSession),
            input("i2", InputSource::User),
            started("r2", "i2"),
        ];
        assert_eq!(stand(&log, &t, &rid("r1"), op), Standing::Allowed);
        assert_eq!(
            stand(&log, &t, &rid("r2"), op),
            Standing::Ask(request_id(&t, &rid("r2"), op))
        );
        // Operate covers read in the same run; read does not cover operate.
        assert_eq!(
            stand(&log, &t, &rid("r1"), Grant::TerminalRead),
            Standing::Allowed
        );
    }

    #[test]
    fn decline_refuses_cancel_asks_again_and_agent_requests_grant_nothing() {
        let t = ThreadId::new("thr_c".to_owned());
        let read = Grant::TerminalRead;
        let q1 = request_id(&t, &rid("r1"), read);
        let mut log = vec![
            input("i1", InputSource::User),
            started("r1", "i1"),
            opened(&q1, "r1", RequestOrigin::Engine),
            resolved(&q1, RequestOutcome::Cancel),
        ];
        let q1b = attempt_id(&q1, 1);
        assert_eq!(
            stand(&log, &t, &rid("r1"), read),
            Standing::Ask(q1b.clone())
        );
        log.extend([
            opened(&q1b, "r1", RequestOrigin::Engine),
            resolved(&q1b, RequestOutcome::Decline),
        ]);
        assert_eq!(stand(&log, &t, &rid("r1"), read), Standing::Declined);
        // A read approval does not grant operate.
        let q1op = request_id(&t, &rid("r1"), Grant::TerminalOperate);
        assert_eq!(
            stand(&log, &t, &rid("r1"), Grant::TerminalOperate),
            Standing::Ask(q1op)
        );
        // An agent-origin request with a grant id grants nothing.
        let q2 = request_id(&t, &rid("r2"), read);
        log.extend([
            input("i2", InputSource::User),
            started("r2", "i2"),
            opened(&q2, "r2", RequestOrigin::Agent),
            resolved(&q2, RequestOutcome::AcceptForSession),
            input("i3", InputSource::User),
            started("r3", "i3"),
        ]);
        assert_eq!(stand(&log, &t, &rid("r2"), read), Standing::Ask(q2));
        assert_eq!(
            stand(&log, &t, &rid("r3"), read),
            Standing::Ask(request_id(&t, &rid("r3"), read))
        );
    }

    #[test]
    fn mixed_or_empty_inputs_are_not_person_runs() {
        let t = ThreadId::new("thr_mix".to_owned());
        let read = Grant::TerminalRead;
        let q1 = request_id(&t, &rid("r1"), read);
        let q2 = request_id(&t, &rid("r2"), read);
        let log = vec![
            input("u1", InputSource::User),
            input("s1", InputSource::System),
            // Coalesced user + system input is not purely person-started: cannot mint Always allow.
            LogEvent::RunStarted(RunStarted {
                run_id: rid("r1"),
                input_ids: vec![InputId::new("u1"), InputId::new("s1")],
                generation: 1,
                engine_ref: None,
            }),
            opened(&q1, "r1", RequestOrigin::Engine),
            resolved(&q1, RequestOutcome::AcceptForSession),
            // Pure person run r2 gets Always allow.
            input("u2", InputSource::User),
            started("r2", "u2"),
            opened(&q2, "r2", RequestOrigin::Engine),
            resolved(&q2, RequestOutcome::AcceptForSession),
            // Another mixed run r3 must NOT inherit r2's Always allow.
            input("u3", InputSource::User),
            input("s3", InputSource::System),
            LogEvent::RunStarted(RunStarted {
                run_id: rid("r3"),
                input_ids: vec![InputId::new("u3"), InputId::new("s3")],
                generation: 1,
                engine_ref: None,
            }),
            // Empty input_ids must NOT inherit Always allow.
            LogEvent::RunStarted(RunStarted {
                run_id: rid("r4"),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            }),
        ];
        // r1 got its own approval, so r1 is Allowed, but did not mint Always allow for r2 before q2.
        assert_eq!(stand(&log[..7], &t, &rid("r1"), read), Standing::Allowed);
        assert_eq!(stand(&log[..7], &t, &rid("r2"), read), Standing::Ask(q2));
        // After r2 minted Always allow, mixed r3 and empty r4 still must ask.
        assert_eq!(
            stand(&log, &t, &rid("r3"), read),
            Standing::Ask(request_id(&t, &rid("r3"), read))
        );
        assert_eq!(
            stand(&log, &t, &rid("r4"), read),
            Standing::Ask(request_id(&t, &rid("r4"), read))
        );
    }

    #[test]
    fn duplicate_open_or_resolve_and_missing_origin_cannot_mutate_standing() {
        let t = ThreadId::new("thr_dup".to_owned());
        let read = Grant::TerminalRead;
        let q1 = request_id(&t, &rid("r1"), read);
        let mut no_origin = opened(&q1, "r1", RequestOrigin::Engine);
        if let LogEvent::RequestOpened(ref mut o) = no_origin {
            o.origin = None;
        }
        // origin: None never grants anything.
        let log_none = vec![
            input("i1", InputSource::User),
            started("r1", "i1"),
            no_origin,
            resolved(&q1, RequestOutcome::AcceptForSession),
        ];
        assert_eq!(
            stand(&log_none, &t, &rid("r1"), read),
            Standing::Ask(q1.clone())
        );

        // Once declined, a duplicate open or duplicate AcceptForSession for the same id cannot flip it.
        let log_dup = vec![
            input("i1", InputSource::User),
            started("r1", "i1"),
            opened(&q1, "r1", RequestOrigin::Engine),
            resolved(&q1, RequestOutcome::Decline),
            opened(&q1, "r1", RequestOrigin::Engine),
            resolved(&q1, RequestOutcome::AcceptForSession),
            input("i2", InputSource::User),
            started("r2", "i2"),
        ];
        assert_eq!(stand(&log_dup, &t, &rid("r1"), read), Standing::Declined);
        assert_eq!(
            stand(&log_dup, &t, &rid("r2"), read),
            Standing::Ask(request_id(&t, &rid("r2"), read))
        );
    }

    #[test]
    fn always_allow_operate_covers_read_in_later_person_runs_only() {
        let t = ThreadId::new("thr_op".to_owned());
        let op = Grant::TerminalOperate;
        let read = Grant::TerminalRead;
        let q1 = request_id(&t, &rid("r1"), op);
        let log = vec![
            input("i1", InputSource::User),
            started("r1", "i1"),
            opened(&q1, "r1", RequestOrigin::Engine),
            resolved(&q1, RequestOutcome::AcceptForSession),
            input("i2", InputSource::User),
            started("r2", "i2"),
            input("i3", InputSource::System),
            started("r3", "i3"),
        ];
        assert_eq!(stand(&log, &t, &rid("r2"), op), Standing::Allowed);
        assert_eq!(stand(&log, &t, &rid("r2"), read), Standing::Allowed);
        assert_eq!(
            stand(&log, &t, &rid("r3"), op),
            Standing::Ask(request_id(&t, &rid("r3"), op))
        );
        assert_eq!(
            stand(&log, &t, &rid("r3"), read),
            Standing::Ask(request_id(&t, &rid("r3"), read))
        );
    }

    #[test]
    fn attempt_of_rejects_zero_and_non_digit_suffixes() {
        let base = request_id(&ThreadId::new("thr_p"), &rid("r1"), Grant::TerminalRead);
        assert_eq!(attempt_of(&base, &base), Some(0));
        assert_eq!(
            attempt_of(&base, &RequestId::new(format!("{base}_1"))),
            Some(1)
        );
        assert_eq!(
            attempt_of(&base, &RequestId::new(format!("{base}_0"))),
            None
        );
        assert_eq!(
            attempt_of(&base, &RequestId::new(format!("{base}_+1"))),
            None
        );
        assert_eq!(attempt_of(&base, &RequestId::new(format!("{base}_"))), None);
    }
}
