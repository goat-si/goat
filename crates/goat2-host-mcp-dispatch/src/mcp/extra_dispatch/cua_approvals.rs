//! Computer-use app approvals.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ Computer Use

pub(super) fn valid_cua_wire_app(
    raw: &str,
    field: &str,
) -> Result<ComputerUseApp, Box<SurfaceResult>> {
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() {
        return Err(Box::new(invalid_params(format!(
            "Application names in {field} must not be empty."
        ))));
    }
    let candidate = ComputerUseApp { app: trimmed };
    if serde_json::to_value(&candidate).is_err() {
        return Err(Box::new(invalid_params(format!(
            "Application name '{}' in {field} is not valid.",
            raw.trim()
        ))));
    }
    Ok(candidate)
}

pub(super) fn clean_cua_apps(
    apps: Option<Vec<String>>,
) -> Result<Vec<ComputerUseApp>, Box<SurfaceResult>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in apps.unwrap_or_default() {
        let candidate = valid_cua_wire_app(&raw, "apps")?;
        if is_excluded(&candidate.app) {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "app_excluded",
                format!(
                    "Application '{}' cannot be controlled by computer use.",
                    candidate.app
                ),
                false,
            )));
        }
        if seen.insert(app_key(&candidate.app)) {
            out.push(candidate);
        }
    }
    Ok(out)
}

pub(super) fn clean_cua_revoke_apps(
    apps: Option<Vec<String>>,
) -> Result<Vec<ComputerUseApp>, Box<SurfaceResult>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in apps.unwrap_or_default() {
        let candidate = valid_cua_wire_app(&raw, "revokeApps")?;
        if seen.insert(app_key(&candidate.app)) {
            out.push(candidate);
        }
    }
    Ok(out)
}

pub(super) fn cua_attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

pub(super) fn cua_attempt_number(id: &RequestId, base: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        rest.strip_prefix('_')?.parse().ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CuaRequestState {
    None,
    Open(RequestId),
    Decided(AppAnswer),
    ClosedAt(u32),
}

pub(super) fn cua_request_state_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    base: &RequestId,
    revoke_base: Option<&RequestId>,
) -> CuaRequestState {
    let mut latest: Option<(u32, CuaRequestState, bool)> = None;
    let mut open_revokes = HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(n) = cua_attempt_number(&o.request_id, base)
                    && latest.as_ref().is_none_or(|(m, _, _)| n >= *m)
                {
                    latest = Some((
                        n,
                        CuaRequestState::Open(o.request_id.clone()),
                        o.code_cell_approval.is_some(),
                    ));
                } else if let Some(revoke) = revoke_base
                    && o.run_id.is_none()
                    && o.computer_use_app.is_some()
                    && cua_attempt_number(&o.request_id, revoke).is_some()
                {
                    open_revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(n) = cua_attempt_number(&r.request_id, base)
                    && let Some((_, _, is_code_cell)) = latest
                        .as_ref()
                        .filter(|(m, st, _)| *m == n && matches!(st, CuaRequestState::Open(_)))
                {
                    let is_code_cell = *is_code_cell;
                    // Inside a `goat_run` code cell, `AcceptForSession` escalation is disallowed;
                    // treat it as undecided so it never grants session-wide or run-level access.
                    let next_state =
                        if is_code_cell && r.outcome == RequestOutcome::AcceptForSession {
                            CuaRequestState::ClosedAt(n)
                        } else {
                            match answer_of(&r.outcome) {
                                Some(answer) => CuaRequestState::Decided(answer),
                                None => CuaRequestState::ClosedAt(n),
                            }
                        };
                    latest = Some((n, next_state, is_code_cell));
                } else if open_revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                    && let Some((
                        n,
                        CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow),
                        is_code_cell,
                    )) = &latest
                {
                    let (n, is_code_cell) = (*n, *is_code_cell);
                    latest = Some((n, CuaRequestState::ClosedAt(n), is_code_cell));
                }
            }
            _ => {}
        }
    }
    latest.map_or(CuaRequestState::None, |(_, state, _)| state)
}

pub(super) async fn read_thread_log_events(
    host: &Host,
    thread_id: &ThreadId,
) -> Result<Vec<LogEvent>, String> {
    let store = host.store().clone();
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || {
        store
            .read_after(&tid, 0)
            .map(|lines| lines.into_iter().map(|l| l.event).collect())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(super) async fn current_always_allowed(host: &Host, thread_id: &ThreadId) -> Vec<String> {
    if let Some(desk) = host.cua_desk().cloned() {
        let tid = thread_id.clone();
        return tokio::task::spawn_blocking(move || {
            desk.always_allowed_apps(&tid).unwrap_or_default()
        })
        .await
        .unwrap_or_default();
    }
    match read_thread_log_events(host, thread_id).await {
        Ok(events) => always_allowed_apps_in(events.iter(), thread_id),
        Err(_) => Vec::new(),
    }
}

pub(super) async fn caller_person_started(host: &Host, caller: &Caller) -> bool {
    if let Some(desk) = host.cua_desk() {
        return desk.person_started(&caller.thread_id, &caller.run_id).await;
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return false;
    };
    match read_thread_log_events(host, &caller.thread_id).await {
        Ok(events) => person_started_in(&card, events.iter(), &caller.run_id),
        Err(_) => false,
    }
}

pub(super) async fn current_thread_mentioned_app(
    host: &Host,
    thread_id: &ThreadId,
    app: &str,
) -> bool {
    if !crate::cua::desk::is_top_level_full_access_person_facing_thread(host, thread_id) {
        return false;
    }
    if let Some(desk) = host.cua_desk() {
        return desk.thread_mentioned_app(thread_id, app).await;
    }
    match read_thread_log_events(host, thread_id).await {
        Ok(events) => {
            crate::cua::desk::mentioned_app_admitted_in(events.iter(), thread_id, app).is_some()
        }
        Err(_) => false,
    }
}

pub(super) async fn current_app_answer(
    host: &Host,
    caller: &Caller,
    app: &str,
) -> Option<AppAnswer> {
    if let Some(desk) = host.cua_desk() {
        return desk.answer(&caller.thread_id, &caller.run_id, app).await;
    }
    let events = read_thread_log_events(host, &caller.thread_id).await.ok()?;
    let base = cua_app_request_id(&caller.thread_id, &caller.run_id, app);
    let revoke_base = cua_revoke_request_base(&caller.thread_id, app);
    match cua_request_state_in(events.iter(), &base, Some(&revoke_base)) {
        CuaRequestState::Decided(answer) => Some(answer),
        _ => None,
    }
}

pub(super) fn revoke_app_without_desk(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &RunId,
    app: &ComputerUseApp,
) -> Result<(), String> {
    let lines = host
        .store()
        .read_after(thread_id, 0)
        .map_err(|e| e.to_string())?;
    let events = || lines.iter().map(|l| &l.event);
    let key = app_key(&app.app);
    let base = cua_app_request_id(thread_id, run_id, &app.app);
    let revoke_base = cua_revoke_request_base(thread_id, &app.app);
    let is_always = always_allowed_apps_in(events(), thread_id)
        .iter()
        .any(|a| app_key(a) == key);
    let is_run_allowed = matches!(
        cua_request_state_in(events(), &base, Some(&revoke_base)),
        CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow)
    );
    let is_mentioned =
        crate::cua::desk::mentioned_app_admitted_in(events(), thread_id, &app.app).is_some();
    if !is_always && !is_run_allowed && !is_mentioned {
        return Ok(());
    }
    let next_attempt = events()
        .filter_map(|e| match e {
            LogEvent::RequestOpened(o) => cua_attempt_number(&o.request_id, &revoke_base),
            _ => None,
        })
        .max()
        .map_or(0, |n| n.saturating_add(1));
    let id = cua_attempt_id(&revoke_base, next_attempt);
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval: None,
        computer_use_app: Some(app.clone()),
        opened_at: None,
        request_id: id.clone(),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary: clamp_chars(
            &format!("Always allow revoked: {}", app.app),
            NEEDS_YOU_SUMMARY_MAX_CHARS,
        ),
        context: Some(format!(
            "Revoked computer use access for {} in this conversation.",
            app.app
        )),
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
    };
    let resolved = RequestResolved {
        request_id: id,
        outcome: RequestOutcome::Withdrawn,
        option_id: None,
        text: Some(format!("Computer use access revoked for {}.", app.app)),
        answers: None,
    };
    host.append(
        thread_id,
        vec![
            LogEvent::RequestOpened(opened),
            LogEvent::RequestResolved(resolved),
        ],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub(super) fn is_computer_use_emergency_stopped(host: &Host) -> bool {
    host.options()
        .app_engine
        .as_ref()
        .is_some_and(|e| e.control_state().emergency_stopped)
        || host
            .screen_state()
            .computer_use_state()
            .borrow()
            .emergency_stopped
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) fn check_plan_mode(
    host: &Host,
    caller: &Caller,
    action: &str,
) -> Result<(), SurfaceResult> {
    if host
        .store()
        .card(&caller.thread_id)
        .is_some_and(|card| host.card_in_plan_mode(&card))
    {
        return Err(crate::core::plan_mode_read_only_error(action));
    }
    Ok(())
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) fn check_cua_available(host: &Host) -> Result<(), SurfaceResult> {
    if !host.settings_store().get().computer_use_enabled {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "computer_use_disabled",
            crate::cua::engine::COMPUTER_USE_DISABLED_TEXT,
            false,
        ));
    }
    if is_computer_use_emergency_stopped(host) {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; a person must resume computer use before requesting or updating app access.",
            false,
        ));
    }
    if !WsHost::serves_computer_use_apps(host) {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "computer_use_unavailable",
            "Computer use desktop app admission is not available on this host.",
            false,
        ));
    }
    Ok(())
}

pub(super) enum CuaApprovalProgress {
    AllApproved,
    Pending {
        first_request_id: RequestId,
        title: String,
    },
}

fn cua_app_title(app: &ComputerUseApp) -> String {
    format!(
        "Allow GOAT to use {}?",
        crate::cua::app_names::app_name(&app.app)
    )
}

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) fn build_cua_approval_request_opened(
    host: &Host,
    caller: &Caller,
    id: RequestId,
    app: &ComputerUseApp,
    purpose: Option<&str>,
    minutes: Option<u64>,
    expires_at: Option<String>,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
) -> (RequestOpened, String) {
    let summary = clamp_chars(&cua_app_title(app), NEEDS_YOU_SUMMARY_MAX_CHARS);
    let mut words = format!(
        "GOAT's computer use wants to read and control {} for this conversation.",
        crate::cua::app_names::app_name_with_id(&app.app)
    );
    if let Some(p) = purpose {
        words.push_str(&format!(
            "\nPurpose: {}",
            goat2_host_ports::core::redaction::redact_card_words(host.approval_values(), p)
        ));
    }
    let mut scope = String::new();
    if let Some(m) = minutes {
        scope.push_str(&format!(
            "\nThis approval request expires in {m} minute(s)."
        ));
    }
    let code_cell_approval = active_code_cell
        .map(|ctx| Box::new(host.code_cell_approval_for_request(&caller.thread_id, &id, ctx)));
    scope.push_str(if code_cell_approval.is_some() {
        "\nApprove: this exact single call only. Decline: not in this run."
    } else {
        "\nApprove: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run."
    });
    let context = words_before_tail(&words, &scope, REQUEST_CONTEXT_MAX_CHARS);
    let item = if code_cell_approval.is_some() {
        // Inside `goat_run`, CUA approvals are strictly scoped per-request/per-target and never
        // offer session-wide `AcceptForSession` escalation.
        let now = crate::util::now_rfc3339();
        Some(Box::new(TurnItem {
            id: ItemId::new(id.to_string()),
            thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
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
                reason: Some(context.clone()),
                options: Some(vec![
                    ApprovalOption {
                        decision: ApprovalDecision::Accept,
                        label: "Approve".to_owned(),
                        warning: None,
                    },
                    ApprovalOption {
                        decision: ApprovalDecision::Decline,
                        label: "Decline".to_owned(),
                        warning: None,
                    },
                ]),
                exact: false,
            },
        }))
    } else {
        None
    };
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval,
        computer_use_app: Some(app.clone()),
        opened_at: None,
        request_id: id,
        run_id: Some(caller.run_id.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.clone(),
        context: Some(context),
        options: None,
        recommended: None,
        item,
        origin: Some(RequestOrigin::Engine),
        expires_at,
        secret: None,
        handoff: None,
    };
    (opened, summary)
}

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) async fn open_cua_app_approvals(
    host: &Host,
    caller: &Caller,
    apps: &[ComputerUseApp],
    purpose: Option<&str>,
    minutes: Option<u64>,
    expires_at: Option<String>,
) -> Result<CuaApprovalProgress, SurfaceResult> {
    let active_code_cell = crate::mcp::code_run::current_active_code_cell();
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return Err(*e),
    };
    check_plan_mode(host, caller, "Computer use")?;
    check_cua_available(host)?;
    let events = read_thread_log_events(host, &caller.thread_id)
        .await
        .map_err(|err| {
            SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read thread log for computer use approval: {err}"),
                true,
            )
        })?;

    let mut to_append: Vec<LogEvent> = Vec::new();
    let mut pending_ids: Vec<(RequestId, String)> = Vec::new();

    for app in apps {
        let base = cua_app_request_id(&caller.thread_id, &caller.run_id, &app.app);
        let revoke_base = cua_revoke_request_base(&caller.thread_id, &app.app);
        match cua_request_state_in(events.iter(), &base, Some(&revoke_base)) {
            CuaRequestState::Decided(AppAnswer::Deny) => {
                return Err(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                ));
            }
            CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => continue,
            CuaRequestState::Open(existing_id) => {
                pending_ids.push((existing_id, cua_app_title(app)));
            }
            CuaRequestState::None => {
                let id = cua_attempt_id(&base, 0);
                let (opened, summary) = build_cua_approval_request_opened(
                    host,
                    caller,
                    id.clone(),
                    app,
                    purpose,
                    minutes,
                    expires_at.clone(),
                    active_code_cell.as_ref(),
                );
                to_append.push(LogEvent::RequestOpened(opened));
                pending_ids.push((id, summary));
            }
            CuaRequestState::ClosedAt(n) => {
                let id = cua_attempt_id(&base, n.saturating_add(1));
                let (opened, summary) = build_cua_approval_request_opened(
                    host,
                    caller,
                    id.clone(),
                    app,
                    purpose,
                    minutes,
                    expires_at.clone(),
                    active_code_cell.as_ref(),
                );
                to_append.push(LogEvent::RequestOpened(opened));
                pending_ids.push((id, summary));
            }
        }
    }

    if !to_append.is_empty()
        && let Err(err) = host.append(&caller.thread_id, to_append)
    {
        return Err(SurfaceResult::err(
            ErrorCode::Internal,
            "storage_failed",
            format!("Failed to open computer use approval request: {err}"),
            true,
        ));
    }

    match pending_ids.into_iter().next() {
        Some((first_request_id, title)) => Ok(CuaApprovalProgress::Pending {
            first_request_id,
            title,
        }),
        None => Ok(CuaApprovalProgress::AllApproved),
    }
}

pub(super) fn is_full_access_user_thread(host: &Host, thread_id: &ThreadId) -> bool {
    crate::cua::desk::is_full_access_cua_thread(host, thread_id)
}

/// Whether the caller's run may use every one of `apps` without the per-app card.
pub(super) async fn caller_full_access_app_run(
    host: &Host,
    caller: &Caller,
    apps: &[ComputerUseApp],
) -> bool {
    for app in apps {
        if !crate::cua::desk::is_full_access_app_run(
            host,
            &caller.thread_id,
            &caller.run_id,
            Some(&app.app),
        )
        .await
        {
            return false;
        }
    }
    !apps.is_empty()
}

/// Whether the caller's run may control the foreground without the card (owner 2026-12-26: always in
/// full access, whoever started the run).
pub(super) async fn caller_full_access_foreground_run(host: &Host, caller: &Caller) -> bool {
    crate::cua::desk::is_full_access_app_run(host, &caller.thread_id, &caller.run_id, None).await
}
