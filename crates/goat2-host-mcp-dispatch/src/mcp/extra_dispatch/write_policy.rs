//! The approval policy for extra write tools.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

impl ExtraWritePolicy {
    pub(super) fn for_path(path: &str) -> Option<Self> {
        match path {
            "pull_request.link" => Some(Self {
                scope: "pr.open".to_owned(),
                allow_session: true,
                summary: "Allow this agent to link a pull request?".to_owned(),
                detail: "The agent wants to run pull_request.link to link a pull request to a thread."
                    .to_owned(),
                handoff_title: "This needs a person's pr.open approval for pull_request.link. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "queue.hold" | "queue.edit" | "queue.cancel" | "queue.reorder" | "queue.resume" => {
                Some(Self {
                    scope: "threads.launch".to_owned(),
                    allow_session: true,
                    summary: "Allow this agent to modify queued runs?".to_owned(),
                    detail: format!(
                        "The agent wants to run {path} to modify queued inputs on a thread."
                    ),
                    handoff_title: format!(
                        "This needs a person's threads.launch approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            }
            "goal.pause" | "goal.resume" => Some(Self {
                scope: "threads.launch".to_owned(),
                allow_session: true,
                summary: "Allow this agent to control a thread goal?".to_owned(),
                detail: format!("The agent wants to run {path} to control a thread's active goal."),
                handoff_title: format!(
                    "This needs a person's threads.launch approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            }),
            "thread.side_chat.create" | "thread.pre_compact_fork" => Some(Self {
                scope: "threads.launch".to_owned(),
                allow_session: true,
                summary: "Allow this agent to create a related thread?".to_owned(),
                detail: format!(
                    "The agent wants to run {path} to create a side chat or pre-compaction context fork."
                ),
                handoff_title: format!(
                    "This needs a person's threads.launch approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            }),
            "task.cancel" => Some(Self {
                scope: "threads.launch".to_owned(),
                allow_session: true,
                summary: "Allow this agent to cancel a delegated task?".to_owned(),
                detail: "The agent wants to run task.cancel to cancel a child or launched task."
                    .to_owned(),
                handoff_title: "This needs a person's threads.launch approval for task.cancel. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "review_findings.record" => Some(Self {
                scope: "review_findings.record".to_owned(),
                allow_session: true,
                summary: "Allow this agent to record review findings?".to_owned(),
                detail: "The agent wants to run review_findings.record to record review findings on a review task."
                    .to_owned(),
                handoff_title: "This needs a person's review_findings.record approval for review_findings.record. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "process.run" => Some(Self {
                scope: "process.run".to_owned(),
                allow_session: true,
                summary: "Allow this agent to run background shell commands?".to_owned(),
                detail: "The agent wants to run process.run to start an asynchronous host shell command."
                    .to_owned(),
                handoff_title: "This needs a person's process.run approval for process.run. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "process.stop" => Some(Self {
                scope: "process.stop".to_owned(),
                allow_session: true,
                summary: "Allow this agent to stop a running background command?".to_owned(),
                detail: "The agent wants to run process.stop to terminate a background process owned by this thread."
                    .to_owned(),
                handoff_title: "This needs a person's process.stop approval for process.stop. GOAT asked them on the needs-you card; call again once they answer."
                    .to_owned(),
            }),
            "server.start" | "server.restart" | "server.stop" | "server.stop_all" => Some(Self {
                scope: path.to_owned(),
                allow_session: true,
                summary: match path {
                    "server.start" => "Allow this agent to start local servers?",
                    "server.restart" => "Allow this agent to restart local servers?",
                    _ => "Allow this agent to stop this project's local servers?",
                }
                .to_owned(),
                detail: format!(
                    "The agent wants to run {path}. A project server runs a shell command and goes on after the turn and the thread."
                ),
                handoff_title: format!(
                    "This needs a person's {path} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            }),
            _ => None,
        }
    }
}

pub(super) fn extra_write_attempt_of(base: &RequestId, id: &RequestId) -> Option<u32> {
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

pub(super) fn extra_write_attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ExtraWriteStanding {
    Allowed,
    Declined,
    Pending(RequestId),
    Ask(RequestId),
}

pub(super) fn extra_write_person_runs<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
) -> HashSet<RunId> {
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

pub(super) fn extra_write_standing_in(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    policy: &ExtraWritePolicy,
) -> ExtraWriteStanding {
    let person = extra_write_person_runs(events.iter().copied());
    let mut requests: HashMap<RequestId, RunId> = HashMap::new();
    let mut resolved_ids: HashSet<RequestId> = HashSet::new();
    let mut always = false;
    let mut latest: Option<(u32, ExtraWriteStanding)> = None;
    let base = crate::control::gate::request_id_for_scope(thread, run, &policy.scope);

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
                if extra_write_attempt_of(
                    &crate::control::gate::request_id_for_scope(thread, opened_run, &policy.scope),
                    &opened.request_id,
                )
                .is_some()
                {
                    requests
                        .entry(opened.request_id.clone())
                        .or_insert_with(|| opened_run.clone());
                }
                if let Some(n) = extra_write_attempt_of(&base, &opened.request_id)
                    && latest.as_ref().is_none_or(|(m, _)| n > *m)
                {
                    latest = Some((n, ExtraWriteStanding::Pending(opened.request_id.clone())));
                }
            }
            LogEvent::RequestResolved(resolved) => {
                let Some(opened_run) = requests.remove(&resolved.request_id) else {
                    continue;
                };
                resolved_ids.insert(resolved.request_id.clone());
                if policy.allow_session
                    && resolved.outcome == RequestOutcome::AcceptForSession
                    && person.contains(&opened_run)
                {
                    always = true;
                }
                if let Some(n) = extra_write_attempt_of(&base, &resolved.request_id)
                    && latest.as_ref().is_some_and(|(m, _)| *m == n)
                {
                    let state = match resolved.outcome {
                        RequestOutcome::Accept => ExtraWriteStanding::Allowed,
                        RequestOutcome::AcceptForSession if policy.allow_session => {
                            ExtraWriteStanding::Allowed
                        }
                        RequestOutcome::Decline => ExtraWriteStanding::Declined,
                        _ => ExtraWriteStanding::Ask(extra_write_attempt_id(
                            &base,
                            n.saturating_add(1),
                        )),
                    };
                    latest = Some((n, state));
                }
            }
            _ => {}
        }
    }

    if policy.allow_session && always && person.contains(run) {
        return ExtraWriteStanding::Allowed;
    }
    match latest {
        Some((_, state)) => state,
        None => ExtraWriteStanding::Ask(base),
    }
}

pub(super) fn extra_write_caller_live(host: &Host, caller: &Caller) -> bool {
    !host.is_shutting_down()
        && host.runtime_of(&caller.thread_id).is_some_and(|rt| {
            rt.active_run.as_ref() == Some(&caller.run_id)
                && rt.process_generation == caller.process_generation
                && !rt.stopping
                && rt.fenced.is_none()
        })
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) fn extra_write_check_preconditions(
    host: &Host,
    caller: &Caller,
) -> Result<RuntimeMode, SurfaceResult> {
    if !extra_write_caller_live(host, caller) {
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
    if host.card_in_plan_mode(&card) {
        return Err(crate::core::plan_mode_read_only_error("Write action"));
    }
    Ok(card.engine.runtime_mode)
}

pub(super) fn extra_write_standing_or_open(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    policy: &ExtraWritePolicy,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
) -> Result<ExtraWriteStanding, ()> {
    let lines = host.store().read_after(thread, 0).map_err(|_| ())?;
    let events: Vec<&LogEvent> = lines.iter().map(|l| &l.event).collect();
    let standing = extra_write_standing_in(&events, thread, run, policy);
    let ExtraWriteStanding::Ask(id) = standing else {
        return Ok(standing);
    };
    let code_cell_approval =
        active_code_cell.map(|ctx| Box::new(host.code_cell_approval_for_request(thread, &id, ctx)));
    let offer_session = code_cell_approval.is_none()
        && policy.allow_session
        && extra_write_person_runs(events.iter().copied()).contains(run);
    let choices = if offer_session {
        "Approve: this run only. Always allow: this thread from now on, in runs a person starts, until revoked. Decline: not in this run."
    } else if !policy.allow_session || code_cell_approval.is_some() {
        "Approve: this exact single call only. Decline: not in this run."
    } else {
        "No person started this run, so an approval counts for this run only. Decline: not in this run."
    };
    let reason = format!("{} {choices}", policy.detail);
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
        title: Some(policy.summary.clone()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: TurnItemBody::ApprovalRequest {
            request_id: id.clone(),
            request_kind: ProviderRequestKind::Permission,
            prompt: Some(policy.summary.clone()),
            reason: Some(reason.clone()),
            options: Some(options),
            exact: false,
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
        summary: policy.summary.clone(),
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
    host.append(thread, vec![LogEvent::RequestOpened(opened)])
        .map_err(|e| {
            tracing::warn!(
                target: "goat2_host::mcp::extra_dispatch",
                "extra write approval request not opened: {e}"
            );
        })?;
    Ok(ExtraWriteStanding::Pending(id))
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) async fn enforce_extra_write_approval(
    host: &Host,
    caller: &Caller,
    path: &str,
) -> Result<(), SurfaceResult> {
    let Some(policy) = ExtraWritePolicy::for_path(path) else {
        return Ok(());
    };
    enforce_extra_write_policy(host, caller, path, policy).await
}

/// The approval gate for one write under `policy` (a path's fixed policy, or one built per call).
// discipline-allow: suppression-reason SurfaceResult is the MCP handlers' refusal type, as for the other handlers in this file.
#[allow(clippy::result_large_err)]
pub(super) async fn enforce_extra_write_policy(
    host: &Host,
    caller: &Caller,
    path: &str,
    policy: ExtraWritePolicy,
) -> Result<(), SurfaceResult> {
    let ask = ExtraWriteAsk::ApprovalRequired;
    enforce_extra_write(host, caller, path, policy, ask).await
}

/// When a write asks a person. Each value also asks where the one before it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtraWriteAsk {
    ApprovalRequired,
    /// In the two automatic modes too.
    UnlessFullAccess,
    /// In full access too, for a run no person stands behind.
    UnlessPersonFullAccess,
}

// discipline-allow: suppression-reason SurfaceResult is the MCP handlers' refusal type, as for the other handlers in this file.
#[allow(clippy::result_large_err)]
pub(super) async fn enforce_extra_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    mut policy: ExtraWritePolicy,
    ask: ExtraWriteAsk,
) -> Result<(), SurfaceResult> {
    let active_code_cell = crate::mcp::code_run::current_active_code_cell();
    let base_scope = policy.scope.clone();
    if let Some(ref ctx) = active_code_cell {
        policy.scope = format!(
            "{}:codecell:{}:{}:{}",
            policy.scope, ctx.lineage_id, ctx.step_index, ctx.fingerprint
        );
        policy.allow_session = false;
    }

    let lacks_person = ask == ExtraWriteAsk::UnlessPersonFullAccess
        && !crate::grants::full_access_person_run(host, caller).await;
    let fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    let runtime_mode = extra_write_check_preconditions(host, caller)?;
    let mode = match runtime_mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        other => other,
    };
    let asks = match mode {
        RuntimeMode::ApprovalRequired => true,
        RuntimeMode::FullAccess => lacks_person,
        _ => ask != ExtraWriteAsk::ApprovalRequired,
    };
    if !asks {
        if mode == RuntimeMode::FullAccess {
            // A Decline the person gave for this write earlier in the run (before raising the
            // thread to full-access, or inside a code cell for this tool) still stands.
            let cloned_host = host.clone();
            let thread = caller.thread_id.clone();
            let run = caller.run_id.clone();
            let tool = path.to_owned();
            let scope_for_check = base_scope.clone();
            let summary = policy.summary.clone();
            let declined = tokio::task::spawn_blocking(move || {
                let _fenced = fenced;
                let base =
                    crate::control::gate::request_id_for_scope(&thread, &run, &scope_for_check);
                cloned_host.store().read_after(&thread, 0).map(|lines| {
                    crate::grants::declined_in_run(
                        lines.iter().map(|l| &l.event),
                        &run,
                        &base,
                        Some(&summary),
                        |p| p == tool,
                    )
                })
            })
            .await;
            return match declined {
                Ok(Ok(false)) if crate::grants::full_access_mode_now(host, &caller.thread_id) => {
                    Ok(())
                }
                Ok(Ok(false)) => Err(crate::grants::mode_changed()),
                Ok(Ok(true)) => Err(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    format!(
                        "A person declined {base_scope} for this run. Ask again in a later run."
                    ),
                    false,
                )),
                _ => Err(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "unavailable",
                    "The write approval could not be checked; nothing ran. Try again.",
                    true,
                )),
            };
        }
        drop(fenced);
        return Ok(());
    }

    let cloned_host = host.clone();
    let thread = caller.thread_id.clone();
    let run = caller.run_id.clone();
    let policy_for_task = policy.clone();
    let active_for_task = active_code_cell.clone();
    let (fenced, standing) = tokio::task::spawn_blocking(move || {
        let standing = extra_write_standing_or_open(
            &cloned_host,
            &thread,
            &run,
            &policy_for_task,
            active_for_task.as_ref(),
        );
        (fenced, standing)
    })
    .await
    .map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            "The write approval could not be checked; nothing ran. Try again.",
            true,
        )
    })?;
    drop(fenced);
    let standing = standing.map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "unavailable",
            "The write approval could not be checked; nothing ran. Try again.",
            true,
        )
    })?;

    match standing {
        ExtraWriteStanding::Allowed => Ok(()),
        ExtraWriteStanding::Declined => Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            format!(
                "A person declined {} for this run. Ask again in a later run.",
                policy.scope
            ),
            false,
        )),
        ExtraWriteStanding::Pending(id) | ExtraWriteStanding::Ask(id) => {
            Err(SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    approval: None,
                    kind: "approval".to_owned(),
                    title: policy.handoff_title,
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
            })
        }
    }
}

/// Direct `ApprovalRequired` capability gate for `Host::task_cancel` (called after argument and
/// ownership checks and before reserving a durable idempotency key).
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(crate) async fn authorize_task_cancel(
    host: &Host,
    caller: &Caller,
) -> Result<(), SurfaceResult> {
    enforce_extra_write_approval(host, caller, "task.cancel").await
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) async fn validate_review_findings_record(
    host: &Host,
    caller: &Caller,
    input: &ReviewFindingsRecordMcpInput,
) -> Result<(ThreadCard, String), SurfaceResult> {
    let task_tid = ThreadId::new(input.task_id.0.trim());
    let task_card = resolve_thread_target(host, caller, Some(&task_tid))
        .map_err(|err| SurfaceResult::from(*err))?;
    let host_for_role = host.clone();
    let tid_for_role = task_card.id.clone();
    let is_review = match tokio::task::spawn_blocking(move || {
        is_review_task_thread(&host_for_role, &tid_for_role)
    })
    .await
    {
        Ok(Ok(flag)) => flag,
        Ok(Err(err)) => {
            return Err(SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to inspect task thread role: {err}"),
                true,
            ));
        }
        Err(err) => {
            return Err(SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                format!("Review role check failed: {err}"),
                true,
            ));
        }
    };
    if !is_review {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "not_a_review_task",
            "review_findings.record only accepts role='review' tasks.",
            false,
        ));
    }
    for entry in &input.entries {
        if let ReviewEntryInput::Decision(d) = entry
            && d.decision == ReviewDecision::Rebutted
            && matches!(d.severity, ReviewSeverity::Critical | ReviewSeverity::High)
            && d.evidence.is_none()
        {
            return Err(invalid_params(format!(
                "Rebutting critical or high severity finding '{}' requires non-null evidence.",
                d.finding_id.0
            )));
        }
    }
    let filename = safe_review_task_filename(task_card.id.as_str())
        .map_err(|err| SurfaceResult::from(*err))?;
    Ok((task_card, filename))
}

/// Pre-key validation + `ApprovalRequired` capability gate for the 7 extra-dispatch write paths.
/// Validates arguments and target ownership BEFORE opening any approval card so invalid calls
/// never trigger bogus approval prompts or consume idempotency keys.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(crate) async fn authorize_extra_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Result<(), SurfaceResult> {
    match path {
        "pull_request.link" => {
            let decoded: PullRequestLinkArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
            if let Some(ref raw) = decoded.url {
                parse_pr_url(raw).map_err(invalid_params)?;
            }
        }
        // Replays still require target access. Only a new reservation resolves the checkout
        // and opens a per-call approval, before any authenticated forge request.
        "pull_request.create" => {
            return pr_create::validate(host, caller, args)
                .map(|_| ())
                .map_err(|r| *r);
        }
        "pull_request.action" => {
            let (_, _, policy) = validate_pr_action(host, caller, args)?;
            return enforce_extra_write_policy(host, caller, path, policy).await;
        }
        "queue.hold" => {
            let decoded: QueueHoldArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            check_queue_target(
                host,
                caller,
                decoded.thread_id.as_ref(),
                decoded.host.as_deref(),
            )?;
        }
        "goal.pause" => {
            let decoded: GoalPauseArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            let card = resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
            check_caller_ceiling(host, caller, &card).map_err(|err| *err)?;
        }
        "goal.resume" => {
            let decoded: GoalResumeArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            let card = resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
            check_caller_ceiling(host, caller, &card).map_err(|err| *err)?;
        }
        "thread.side_chat.create" => {
            let decoded: ThreadSideChatCreateArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            let card = resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
            check_caller_ceiling(host, caller, &card).map_err(|err| *err)?;
        }
        "thread.pre_compact_fork" => {
            let decoded: ThreadPreCompactForkArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            let card = resolve_thread_target(host, caller, decoded.thread_id.as_ref())
                .map_err(|err| SurfaceResult::from(*err))?;
            check_caller_ceiling(host, caller, &card).map_err(|err| *err)?;
        }
        "queue.edit" => {
            let decoded: QueueEditArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if decoded.text.trim().is_empty() {
                return Err(invalid_params("text must not be empty."));
            }
            check_queue_target(
                host,
                caller,
                decoded.thread_id.as_ref(),
                decoded.host.as_deref(),
            )?;
        }
        "queue.cancel" => {
            let decoded: QueueCancelArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            check_queue_target(
                host,
                caller,
                decoded.thread_id.as_ref(),
                decoded.host.as_deref(),
            )?;
        }
        "queue.reorder" => {
            let decoded: QueueReorderArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if decoded.queued_run_id.is_some() == decoded.queued_run_ids.is_some() {
                return Err(invalid_params(
                    "Provide either queuedRunId (with optional beforeRunId) or queuedRunIds.",
                ));
            }
            if decoded.before_run_id.is_some() && decoded.queued_run_id.is_none() {
                return Err(invalid_params(
                    "beforeRunId can only be used with queuedRunId.",
                ));
            }
            check_queue_target(
                host,
                caller,
                decoded.thread_id.as_ref(),
                decoded.host.as_deref(),
            )?;
            validate_queue_reorder_args(&decoded)?;
        }
        "queue.resume" => {
            let decoded: QueueResumeArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            check_queue_target(
                host,
                caller,
                decoded.thread_id.as_ref(),
                decoded.host.as_deref(),
            )?;
        }
        "review_findings.record" => {
            let decoded: ReviewFindingsRecordMcpInput = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            let _ = validate_review_findings_record(host, caller, &decoded).await?;
        }
        "task.cancel" => {
            let decoded: api::TaskCancelArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if let Some(raw) = decoded.reason.as_deref() {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(invalid_params("reason must not be blank"));
                }
                if trimmed.encode_utf16().count() > 2000 {
                    return Err(invalid_params("reason exceeds 2000 characters"));
                }
            }
            if let Some(ref req_id) = decoded.client_request_id
                && (req_id.trim().is_empty() || req_id.encode_utf16().count() > 256)
            {
                return Err(invalid_params(
                    "clientRequestId must be 1 to 256 non-blank characters",
                ));
            }
            let card = host
                .own_child_or_launch(caller, &decoded.task_id)
                .map_err(|e| *e)?;
            if card.id == caller.thread_id {
                return Err(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "not_your_child",
                    "a thread may only act on its own children",
                    false,
                ));
            }
        }
        "process.run" => {
            let decoded: ProcessRunArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if decoded.command.trim().is_empty() {
                return Err(invalid_params("command must not be blank"));
            }
            if decoded.client_request_id.trim().is_empty()
                || decoded.client_request_id.encode_utf16().count() > 256
            {
                return Err(invalid_params(
                    "clientRequestId must be 1 to 256 non-blank characters",
                ));
            }
        }
        "process.stop" => {
            let decoded: ProcessStopArgs = serde_json::from_value(args.clone())
                .map_err(|err| invalid_params(err.to_string()))?;
            if decoded.process_id.trim().is_empty() {
                return Err(invalid_params("processId must not be blank"));
            }
        }
        "server.start" | "server.restart" | "server.stop" | "server.stop_all" => {
            server::check_write(host, caller, path, args)?;
        }
        "ssh.host_prepare" => {
            let (_, _, policy) = validate_ssh_host_prepare(host, caller, args)?;
            return enforce_extra_write_policy(host, caller, path, policy).await;
        }
        p if goat2_host_ports::mcp::cloud::is_write(p) => {
            return cloud::authorize(host, caller, p, args).await;
        }
        _ => return Ok(()),
    }

    enforce_extra_write_approval(host, caller, path).await
}
