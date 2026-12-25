//! Authorization and run-fence gate for scheduled task MCP mutations (`schedule.create`,
//! `schedule.update`, `schedule.delete`, `schedule.run`).
//!
//! Policy:
//! - Every scheduled task write acquires the calling thread's run fence (`fence_lock`) and
//!   verifies the caller run is still live (`no_active_run` otherwise).
//! - Recursive `schedule.create` from an active scheduled task run (fresh thread OR bound thread)
//!   is hard-blocked with `PermissionDenied` (`recursive_schedule_forbidden`) before opening any
//!   approval card.
//! - `schedule.run` requires `RuntimeMode::FullAccess` (`not_allowed` otherwise).
//! - `schedule.update` enforces project scope and privilege ceiling BEFORE opening an approval
//!   card so restricted callers cannot escalate onto higher-privilege tasks.
//! - A routine started by a webhook or an app event is the person's to set up: an agent creates, changes
//!   or deletes one only in the main bot's chat on the person's own messages ([event_routines]).
//! - When the calling thread is in `RuntimeMode::ApprovalRequired` (or `Unknown`), `schedule.create`,
//!   `schedule.update`, and `schedule.delete` require explicit person approval via an inline
//!   `grant_*` `RequestKind::Approval` card (`RequestOrigin::Engine`), returning `NeedsHuman`
//!   without consuming `clientRequestId` until approved (or `capability_denied` if declined).

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, InputSource, ItemId, LogEvent, ProviderRequestKind,
    RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RunId, RuntimeMode,
    ThreadCard, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use tokio::sync::OwnedMutexGuard;

use crate::api::{Caller, ErrorCode, Handoff, NextCall, SurfaceResult};
use crate::core::Host;
use crate::core::mcp_ops::event_routines;
use crate::core::scope_ceiling::{self, TaskReach};

const PREFIX: &str = "grant_";
const SCHEDULE_WRITE_SCOPE: &str = "schedule.write";

/// Request ID for the `schedule.write` approval scope in one thread and run.
pub(crate) fn request_id_for_schedule_write(thread: &ThreadId, run: &RunId) -> RequestId {
    RequestId::new(format!(
        "{PREFIX}{}",
        crate::util::stable_id(&[thread.as_str(), "grant", SCHEDULE_WRITE_SCOPE, run.as_str()])
    ))
}

fn attempt_of(base: &RequestId, id: &RequestId) -> Option<u32> {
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

fn attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Standing {
    Allowed,
    Declined,
    Pending(RequestId),
    Ask(RequestId),
}

fn person_runs<'a>(events: impl IntoIterator<Item = &'a LogEvent>) -> HashSet<RunId> {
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

fn standing_in(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    cell_scope: Option<&crate::control::gate::CodeCellGateScope>,
) -> Standing {
    if let Some(cell) = cell_scope {
        let base = crate::control::gate::request_id_for_code_cell_scope(
            thread,
            run,
            SCHEDULE_WRITE_SCOPE,
            cell,
        );
        let mut requests: HashSet<RequestId> = HashSet::new();
        let mut resolved_ids: HashSet<RequestId> = HashSet::new();
        let mut latest: Option<(u32, Standing)> = None;

        for event in events {
            match event {
                LogEvent::RequestOpened(opened)
                    if opened.origin == Some(RequestOrigin::Engine)
                        && opened.kind == RequestKind::Approval
                        && crate::grants::is_grant_request(&opened.request_id) =>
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
    let mut requests: HashMap<RequestId, RunId> = HashMap::new();
    let mut resolved_ids: HashSet<RequestId> = HashSet::new();
    let mut always = false;
    let mut latest: Option<(u32, Standing)> = None;
    let base = request_id_for_schedule_write(thread, run);

    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && crate::grants::is_grant_request(&opened.request_id) =>
            {
                if resolved_ids.contains(&opened.request_id) {
                    continue;
                }
                let Some(opened_run) = &opened.run_id else {
                    continue;
                };
                if attempt_of(
                    &request_id_for_schedule_write(thread, opened_run),
                    &opened.request_id,
                )
                .is_some()
                {
                    requests
                        .entry(opened.request_id.clone())
                        .or_insert_with(|| opened_run.clone());
                }
                if let Some(n) = attempt_of(&base, &opened.request_id)
                    && latest.as_ref().is_none_or(|(m, _)| n > *m)
                {
                    latest = Some((n, Standing::Pending(opened.request_id.clone())));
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
                if let Some(n) = attempt_of(&base, &resolved.request_id)
                    && latest.as_ref().is_some_and(|(m, _)| *m == n)
                {
                    let state = match resolved.outcome {
                        RequestOutcome::Accept | RequestOutcome::AcceptForSession => {
                            Standing::Allowed
                        }
                        RequestOutcome::Decline => Standing::Declined,
                        _ => Standing::Ask(attempt_id(&base, n.saturating_add(1))),
                    };
                    latest = Some((n, state));
                }
            }
            _ => {}
        }
    }

    if always && person.contains(run) {
        return Standing::Allowed;
    }
    match latest {
        Some((_, state)) => state,
        None => Standing::Ask(base),
    }
}

fn runtime_mode_rank(mode: &RuntimeMode) -> u8 {
    match mode {
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

fn normalize_runtime_mode(mode: &RuntimeMode) -> RuntimeMode {
    match mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        other => other.clone(),
    }
}

#[allow(clippy::result_large_err)]
fn check_preconditions(host: &Host, caller: &Caller) -> Result<ThreadCard, SurfaceResult> {
    if !host.caller_live(caller) {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "no_active_run",
            "the calling run has ended, so nothing was written",
            false,
        ));
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return Err(SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        ));
    };
    if card.archived_at.is_some() {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "thread_archived",
            "the calling thread is archived",
            false,
        ));
    }
    Ok(card)
}

#[allow(clippy::result_large_err)]
fn check_task_scope_and_ceiling(
    host: &Host,
    card: &ThreadCard,
    path: &str,
    target_task_id: Option<&str>,
    mutates_execution: bool,
) -> Result<(), SurfaceResult> {
    let Some(task_id) = target_task_id else {
        return Ok(());
    };
    let caller_project_id = card
        .project_id
        .as_ref()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "default".to_owned());
    let existing = match host.scheduled_tasks().get_task(task_id) {
        Ok(Some(task)) => task,
        Ok(None) => return Ok(()),
        Err(_) => return Ok(()),
    };
    if let Err(error) = existing.check_caller(Some(&caller_project_id)) {
        return Err(goat2_host_ports::core::mcp_ops::schedule_error_to_surface(
            error,
        ));
    }
    if path == "schedule.update" && mutates_execution {
        let caller_mode = normalize_runtime_mode(&card.engine.runtime_mode);
        let effective_mode = if let Some(bound_id) = existing.bound_thread_id.as_deref() {
            host.store()
                .card(&ThreadId::new(bound_id.to_owned()))
                .map(|c| normalize_runtime_mode(&c.engine.runtime_mode))
                .unwrap_or(RuntimeMode::FullAccess)
        } else {
            existing
                .creator_runtime_mode
                .as_ref()
                .map(normalize_runtime_mode)
                .unwrap_or(RuntimeMode::FullAccess)
        };
        if runtime_mode_rank(&caller_mode) < runtime_mode_rank(&effective_mode) {
            return Err(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "caller runtime mode cannot modify a higher-privilege scheduled task",
                false,
            ));
        }
    }
    Ok(())
}

fn standing_or_open(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    path: &str,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
    machine: Option<&str>,
) -> Result<Standing, ()> {
    let cell_scope = active_code_cell.map(crate::control::gate::CodeCellGateScope::from_active);
    let (standing, person_run) = host
        .gate_logs()
        .with_events(host.store().as_ref(), thread, |events| {
            (
                standing_in(events, thread, run, cell_scope.as_ref()),
                person_runs(events.iter().copied()).contains(run),
            )
        })
        .map_err(|_| ())?;
    let Standing::Ask(id) = standing else {
        return Ok(standing);
    };
    let code_cell_approval =
        active_code_cell.map(|ctx| Box::new(host.code_cell_approval_for_request(thread, &id, ctx)));
    // Inside a goat_run code cell, approval is strictly 1-call only (never AcceptForSession).
    let offer_session = active_code_cell.is_none() && code_cell_approval.is_none() && person_run;
    // A write with host names the machine whose scheduled tasks it changes.
    let on = machine.map(|m| format!(" on {m}")).unwrap_or_default();
    let summary = format!("Allow this agent to manage scheduled tasks{on}?");
    let choices = if offer_session {
        "Approve: this run only. Always allow: this thread from now on, in runs a person starts, until revoked. Decline: not in this run."
    } else if code_cell_approval.is_some() {
        "Approve: this exact single call only. Decline: not in this run."
    } else {
        "No person started this run, so an approval counts for this run only. Decline: not in this run."
    };
    let reason = format!(
        "The agent wants to run {path}{on} to create, change, or delete a persistent scheduled task. {choices}"
    );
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
        title: Some(summary.clone()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: TurnItemBody::ApprovalRequest {
            request_id: id.clone(),
            request_kind: ProviderRequestKind::Permission,
            prompt: Some(summary.clone()),
            reason: Some(reason.clone()),
            options: Some(options),
            exact: false,
        },
    };
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval,
        opened_at: None,
        computer_use_app: None,
        request_id: id.clone(),
        run_id: Some(run.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary,
        context: Some(reason),
        options: None,
        recommended: None,
        item: Some(Box::new(item)),
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    host.append(thread, vec![LogEvent::RequestOpened(opened)])
        .map_err(|e| {
            tracing::warn!(target: "goat2_host::scheduled_tasks", "schedule write approval request not opened: {e}");
        })?;
    Ok(Standing::Pending(id))
}

/// Acquires the calling thread's run fence and verifies authorization for a scheduled task write.
/// Returns the held fence guard on authorization so synchronous schedule writes commit atomically
/// inside the active run. Callers that subsequently dispatch onto an actor (`schedule.run`) MUST
/// drop the returned guard before awaiting the actor round-trip to prevent self-deadlock.
#[allow(clippy::result_large_err)]
pub async fn fence_and_authorize_schedule_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    target_task_id: Option<&str>,
    mutates_execution: bool,
    event_driven: bool,
) -> Result<OwnedMutexGuard<()>, SurfaceResult> {
    // Capture task-local Code Mode call context BEFORE spawning blocking work so concurrent outer
    // calls on the same thread never inherit it, and scope approvals strictly to this single call.
    let active_code_cell = crate::mcp::code_run::current_active_code_cell();
    let fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    let card = check_preconditions(host, caller)?;
    if host.is_thread_in_plan_mode(&caller.thread_id) {
        return Err(crate::control::gate::plan_mode_read_only(path));
    }

    // Hard-block recursive `schedule.create` and `schedule.run` from any active scheduled task
    // run (or child/launched descendant of one) before opening any approval card or consuming
    // an idempotency key. Fail closed if lineage logs cannot be read.
    if matches!(path, "schedule.create" | "schedule.run") {
        match host
            .scheduled_tasks()
            .is_scheduled_task_origin(host, &caller.thread_id, &caller.run_id)
            .await
        {
            Ok(true) => {
                let verb = if path == "schedule.run" {
                    "trigger"
                } else {
                    "create"
                };
                return Err(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "recursive_schedule_forbidden",
                    format!(
                        "Scheduled task runs (and threads they spawn) cannot recursively {verb} scheduled tasks."
                    ),
                    false,
                ));
            }
            Ok(false) => {}
            Err(()) => return Err(unavailable()),
        }
    }

    // A task of another machine, or a run of one that would leave this bot's limits, is refused before any card too.
    if path != "schedule.delete" {
        let named = goat2_host_ports::remote_symmetry::schedule_machine();
        if let Some(name) = named.as_deref()
            && !matches!(
                crate::mcp::remote_dispatch::resolve_target_host(host, Some(name)),
                Ok(None)
            )
        {
            scope_ceiling::refuse_other_machine(host, caller)?;
        }
        if let Some(id) = target_task_id {
            match host.scheduled_tasks().get_task(id) {
                Ok(Some(task)) => {
                    scope_ceiling::refuse_wider_task(host, caller, TaskReach::stored(&task))?;
                }
                Ok(None) => {}
                Err(_) => scope_ceiling::refuse_unread_task(host, caller)?,
            }
        }
    }

    // Before any approval card: a person must not be asked to approve what is refused anyway.
    if path != "schedule.run"
        && (event_driven
            || target_task_id.is_some_and(|id| event_routines::is_event_routine(host, id)))
    {
        event_routines::person_asked(host, caller).map_err(|refused| *refused)?;
    }

    // `schedule.run` always requires full-access mode.
    if path == "schedule.run" {
        if !matches!(card.engine.runtime_mode, RuntimeMode::FullAccess) {
            return Err(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "schedule.run requires full-access runtime mode",
                false,
            ));
        }
        check_task_scope_and_ceiling(host, &card, path, target_task_id, true)?;
        return Ok(fenced);
    }

    // Enforce project scope and runtime-mode privilege ceiling BEFORE requesting user approval.
    check_task_scope_and_ceiling(host, &card, path, target_task_id, mutates_execution)?;

    // In `ApprovalRequired` (or `Unknown`), require explicit person approval on the needs-you dock.
    let mode = normalize_runtime_mode(&card.engine.runtime_mode);
    if !matches!(mode, RuntimeMode::ApprovalRequired) {
        if mode == RuntimeMode::FullAccess {
            // A Decline the person gave for schedule writes earlier in the run (before raising
            // the thread to full-access, or inside a code cell for a schedule tool) still stands.
            let cloned_host = host.clone();
            let thread = caller.thread_id.clone();
            let run = caller.run_id.clone();
            let (fenced, declined) = tokio::task::spawn_blocking(move || {
                let base = request_id_for_schedule_write(&thread, &run);
                let declined = cloned_host.store().read_after(&thread, 0).map(|lines| {
                    crate::grants::declined_in_run(
                        lines.iter().map(|l| &l.event),
                        &run,
                        &base,
                        None,
                        |p| p.starts_with("schedule."),
                    )
                });
                (fenced, declined)
            })
            .await
            .map_err(|_| unavailable())?;
            if declined.map_err(|_| unavailable())? {
                return Err(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    format!(
                        "A person declined {SCHEDULE_WRITE_SCOPE} for this run. Ask again in a later run."
                    ),
                    false,
                ));
            }
            if !crate::grants::full_access_mode_now(host, &caller.thread_id) {
                return Err(crate::grants::mode_changed());
            }
            return Ok(fenced);
        }
        return Ok(fenced);
    }

    let cloned_host = host.clone();
    let thread = caller.thread_id.clone();
    let run = caller.run_id.clone();
    let path_owned = path.to_owned();
    let active_for_task = active_code_cell.clone();
    // Read here: a task-local does not reach the blocking task below.
    let machine = goat2_host_ports::remote_symmetry::schedule_machine();
    let (fenced, standing) = tokio::task::spawn_blocking(move || {
        let standing = standing_or_open(
            &cloned_host,
            &thread,
            &run,
            &path_owned,
            active_for_task.as_ref(),
            machine.as_deref(),
        );
        (fenced, standing)
    })
    .await
    .map_err(|_| unavailable())?;
    let standing = standing.map_err(|_| unavailable())?;

    match standing {
        Standing::Allowed => Ok(fenced),
        Standing::Declined => Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            format!(
                "A person declined {SCHEDULE_WRITE_SCOPE} for this run. Ask again in a later run."
            ),
            false,
        )),
        Standing::Pending(id) | Standing::Ask(id) => Err(needs_human(&id, path)),
    }
}

fn needs_human(id: &RequestId, path: &str) -> SurfaceResult {
    SurfaceResult::NeedsHuman {
        cell_abort: None,
        handoff: Handoff {
            handoff_id: id.to_string(),
            approval: None,
            kind: "approval".to_owned(),
            title: format!(
                "This needs a person's {SCHEDULE_WRITE_SCOPE} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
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
    }
}

fn unavailable() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "unavailable",
        "The scheduled task approval could not be checked; nothing ran. Try again.",
        true,
    )
}

/// P1-03.7 (c) review P2: the gate view, compacted to bounded memory, decides schedule writes
/// for the live run as the whole log does.
#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::control::gate::{CodeCellGateScope, request_id_for_code_cell_scope};
    use crate::gate_log::GateEvents;
    use crate::gate_log::fixture::{self, Always, Live};

    #[test]
    fn a_compacted_gate_view_decides_schedule_writes_as_the_whole_log() {
        let thread = fixture::thread();
        let cell = CodeCellGateScope {
            lineage_id: "lineage".into(),
            step_index: 2,
            fingerprint: "fp".into(),
        };
        for in_cell in [false, true] {
            for always in Always::ALL {
                for live in Live::ALL {
                    let ask = |run: &RunId| {
                        if in_cell {
                            request_id_for_code_cell_scope(
                                &thread,
                                run,
                                SCHEDULE_WRITE_SCOPE,
                                &cell,
                            )
                        } else {
                            request_id_for_schedule_write(&thread, run)
                        }
                    };
                    let (chunks, run) = fixture::gate_history(&ask, always, live, 3);
                    let (viewed, whole, _) =
                        fixture::decide_both::<GateEvents, _>(&chunks, |events| {
                            (
                                standing_in(events, &thread, &run, None),
                                standing_in(events, &thread, &run, Some(&cell)),
                                person_runs(events.iter().copied()).contains(&run),
                            )
                        });
                    assert_eq!(viewed, whole, "cell {in_cell} {always:?} {live:?}");
                }
            }
        }
    }
}
