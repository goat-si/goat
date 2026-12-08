//! computer_use.request, foreground request and update.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

pub(super) async fn handle_computer_use_request(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: ComputerUseRequestArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let purpose = args.purpose.trim().to_owned();
    if purpose.is_empty() {
        return invalid_params("purpose must not be empty.");
    }
    if args.minutes.is_some() && args.timeout_ms.is_some() {
        return invalid_params("Pass either minutes or timeoutMs, not both.");
    }
    let expires_at = if let Some(mins) = args.minutes {
        if !(1..=MAX_CUA_MINUTES).contains(&mins) {
            return invalid_params("minutes must be between 1 and 1440.");
        }
        let duration_ms = (mins * 60_000) as i64;
        Some(
            (chrono::Utc::now() + chrono::Duration::milliseconds(duration_ms))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        )
    } else if let Some(ms) = args.timeout_ms {
        if ms == 0 {
            return invalid_params("timeoutMs must be at least 1.");
        }
        let clamped = ms.min(MAX_CUA_TIMEOUT_MS) as i64;
        Some(
            (chrono::Utc::now() + chrono::Duration::milliseconds(clamped))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        )
    } else {
        None
    };

    let foreground = args.foreground.unwrap_or(false);

    if foreground {
        if args.apps.is_some() {
            return invalid_params("apps must be omitted when foreground is true.");
        }
        return handle_computer_use_foreground_request(
            host,
            caller,
            purpose,
            args.minutes,
            expires_at,
        )
        .await;
    }

    let requested_apps = match clean_cua_apps(args.apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    if requested_apps.is_empty() {
        return invalid_params("apps must name at least one application.");
    }

    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }

    let serves_cua = WsHost::serves_computer_use_apps(host);
    let always_allowed = current_always_allowed(host, &caller.thread_id).await;

    let always_keys: HashSet<String> = always_allowed.iter().map(|a| app_key(a)).collect();
    let person_started = caller_person_started(host, caller).await;
    // Owner policy: in `RuntimeMode::FullAccess`, Computer Use auto-admits all non-excluded apps
    // and actions with zero human approval prompts for person-started top-level user runs with no
    // explicit same-run denial, and retains thread-scoped `@App` / `@Window` mention admission for
    // bound scheduled / follow-up runs on the same FullAccess thread (#4443).
    let full_access_thread = is_full_access_user_thread(host, &caller.thread_id);
    let full_access = person_started && full_access_thread;

    let mut unapproved = Vec::new();
    let mut mention_admitted_apps = Vec::new();

    for app in &requested_apps {
        match current_app_answer(host, caller, &app.app).await {
            Some(AppAnswer::Deny) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
            Some(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => {}
            None if full_access => {}
            None if full_access_thread
                && current_thread_mentioned_app(host, &caller.thread_id, &app.app).await =>
            {
                mention_admitted_apps.push(app.app.clone());
            }
            None if person_started && always_keys.contains(&app_key(&app.app)) => {}
            None => unapproved.push(app.clone()),
        }
    }

    let app_names: Vec<String> = requested_apps.iter().map(|a| a.app.clone()).collect();
    // Owner policy: in `RuntimeMode::FullAccess` on a person-started non-Plan run, Computer Use
    // auto-admits non-excluded apps with zero human approval prompts while still enforcing
    // explicit `AppAnswer::Deny`, excluded-app protection, Plan mode, and post-fence checks.
    if full_access {
        let fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        for app in &requested_apps {
            if matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::Deny)
            ) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
        }
        let still_full_access = caller_person_started(host, caller).await
            && host.store().card(&caller.thread_id).is_some_and(|card| {
                !host.card_in_plan_mode(&card)
                    && card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
            });
        if still_full_access {
            return SurfaceResult::ok(json!({
                "granted": true,
                "purpose": purpose,
                "apps": app_names,
                "foreground": false,
                "minutes": args.minutes,
                "alwaysAllowedApps": always_allowed,
                "servesComputerUseApps": serves_cua,
            }));
        }
        drop(fenced);
        // Thread lost FullAccess before/during the fence: rebuild `unapproved` for any app that
        // lacks an explicit allow/always-allow answer so we fail closed instead of granting.
        for app in &requested_apps {
            let explicit = matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow)
            );
            if !(explicit || person_started && always_keys.contains(&app_key(&app.app))) {
                unapproved.push(app.clone());
            }
        }
    }

    if unapproved.is_empty() {
        // Fence early grant so an ended/stale run can never be granted computer use.
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        for app in &requested_apps {
            if matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::Deny)
            ) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
        }
        // Re-verify any mention-admitted apps post-fence so a concurrent mode downgrade or
        // revocation cannot slip through; invalidate only the specific app(s) no longer valid.
        let mut invalidated_mentions = HashSet::new();
        if !mention_admitted_apps.is_empty() {
            if !is_full_access_user_thread(host, &caller.thread_id) {
                for app_name in &mention_admitted_apps {
                    invalidated_mentions.insert(app_key(app_name));
                }
            } else {
                for app_name in &mention_admitted_apps {
                    if !current_thread_mentioned_app(host, &caller.thread_id, app_name).await {
                        invalidated_mentions.insert(app_key(app_name));
                    }
                }
            }
        }
        if invalidated_mentions.is_empty() {
            return SurfaceResult::ok(json!({
                "granted": true,
                "purpose": purpose,
                "apps": app_names,
                "foreground": false,
                "minutes": args.minutes,
                "alwaysAllowedApps": always_allowed,
                "servesComputerUseApps": serves_cua,
            }));
        }
        for app in &requested_apps {
            if invalidated_mentions.contains(&app_key(&app.app)) {
                unapproved.push(app.clone());
            }
        }
    }

    match open_cua_app_approvals(
        host,
        caller,
        &unapproved,
        Some(&purpose),
        args.minutes,
        expires_at.clone(),
    )
    .await
    {
        Ok(CuaApprovalProgress::AllApproved) => SurfaceResult::ok(json!({
            "granted": true,
            "purpose": purpose,
            "apps": app_names,
            "foreground": false,
            "minutes": args.minutes,
            "alwaysAllowedApps": always_allowed,
            "servesComputerUseApps": serves_cua,
        })),
        Ok(CuaApprovalProgress::Pending {
            first_request_id,
            title,
        }) => SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: first_request_id.to_string(),
                approval: None,
                kind: "approval".to_owned(),
                title,
                state: "open".to_owned(),
                expires_at,
                target_path: "computer_use.request".to_owned(),
            },
            next: None,
            cell_abort: None,
        },
        Err(err_res) => err_res,
    }
}

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) fn build_cua_foreground_approval_request_opened(
    caller: &Caller,
    id: RequestId,
    purpose: &str,
    minutes: Option<u64>,
    expires_at: Option<String>,
) -> (RequestOpened, String) {
    let summary = clamp_chars(
        "Allow GOAT foreground computer use?",
        NEEDS_YOU_SUMMARY_MAX_CHARS,
    );
    let mut context = format!(
        "GOAT's computer use wants temporary foreground desktop control for this run.\nPurpose: {purpose}"
    );
    if let Some(m) = minutes {
        context.push_str(&format!(
            "\nThis approval request expires in {m} minute(s)."
        ));
    }
    context.push_str(
        "\nApprove: this run only (can bring windows to the front and use foreground input). Decline: not in this run.",
    );
    let clamped_context = clamp_chars(&context, REQUEST_CONTEXT_MAX_CHARS);
    let now = crate::util::now_rfc3339();
    let item = Some(Box::new(TurnItem {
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
            reason: Some(clamped_context.clone()),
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
        },
    }));
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval: None,
        computer_use_app: None,
        opened_at: None,
        request_id: id,
        run_id: Some(caller.run_id.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.clone(),
        context: Some(clamped_context),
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

pub(super) async fn handle_computer_use_foreground_request(
    host: &Host,
    caller: &Caller,
    purpose: String,
    minutes: Option<u64>,
    expires_at: Option<String>,
) -> SurfaceResult {
    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }
    let serves_cua = WsHost::serves_computer_use_apps(host);
    let always_allowed = current_always_allowed(host, &caller.thread_id).await;
    let person_started = caller_person_started(host, caller).await;
    let full_access = person_started && is_full_access_user_thread(host, &caller.thread_id);

    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }
    let events = match read_thread_log_events(host, &caller.thread_id).await {
        Ok(events) => events,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to read thread log for foreground approval: {err}"),
                true,
            );
        }
    };
    let base = crate::cua::desk::foreground_request_id(&caller.thread_id, &caller.run_id);
    let granted_ok = || {
        SurfaceResult::ok(json!({
            "granted": true,
            "purpose": purpose,
            "apps": [],
            "foreground": true,
            "minutes": minutes,
            "alwaysAllowedApps": always_allowed,
            "servesComputerUseApps": serves_cua,
        }))
    };
    match cua_request_state_in(events.iter(), &base, None) {
        CuaRequestState::Decided(AppAnswer::Deny) => SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "foreground_denied",
            "Foreground computer use was declined in this run.",
            false,
        ),
        CuaRequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => granted_ok(),
        CuaRequestState::None if full_access => {
            let still_full_access = caller_person_started(host, caller).await
                && host.store().card(&caller.thread_id).is_some_and(|card| {
                    !host.card_in_plan_mode(&card)
                        && card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
                });
            if still_full_access {
                return granted_ok();
            }
            let id = cua_attempt_id(&base, 0);
            let (opened, title) = build_cua_foreground_approval_request_opened(
                caller,
                id.clone(),
                &purpose,
                minutes,
                expires_at.clone(),
            );
            if let Err(err) = host.append(&caller.thread_id, vec![LogEvent::RequestOpened(opened)])
            {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to open foreground computer use approval request: {err}"),
                    true,
                );
            }
            SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    approval: None,
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "computer_use.request".to_owned(),
                },
                next: None,
                cell_abort: None,
            }
        }
        CuaRequestState::Open(existing_id) => SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: existing_id.to_string(),
                approval: None,
                kind: "approval".to_owned(),
                title: "Allow GOAT foreground computer use?".to_owned(),
                state: "open".to_owned(),
                expires_at,
                target_path: "computer_use.request".to_owned(),
            },
            next: None,
            cell_abort: None,
        },
        CuaRequestState::None => {
            let id = cua_attempt_id(&base, 0);
            let (opened, title) = build_cua_foreground_approval_request_opened(
                caller,
                id.clone(),
                &purpose,
                minutes,
                expires_at.clone(),
            );
            if let Err(err) = host.append(&caller.thread_id, vec![LogEvent::RequestOpened(opened)])
            {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to open foreground computer use approval request: {err}"),
                    true,
                );
            }
            SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    approval: None,
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "computer_use.request".to_owned(),
                },
                next: None,
                cell_abort: None,
            }
        }
        CuaRequestState::ClosedAt(n) => {
            let id = cua_attempt_id(&base, n.saturating_add(1));
            let (opened, title) = build_cua_foreground_approval_request_opened(
                caller,
                id.clone(),
                &purpose,
                minutes,
                expires_at.clone(),
            );
            if let Err(err) = host.append(&caller.thread_id, vec![LogEvent::RequestOpened(opened)])
            {
                return SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to open foreground computer use approval request: {err}"),
                    true,
                );
            }
            SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    approval: None,
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "computer_use.request".to_owned(),
                },
                next: None,
                cell_abort: None,
            }
        }
    }
}

pub(super) async fn handle_computer_use_update(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: ComputerUseUpdateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.enabled.is_some() {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Thread callers cannot enable or disable host-wide computer use; ask a person in Settings.",
            false,
        );
    }
    let requested_apps = match clean_cua_apps(args.apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    let revoke_apps = match clean_cua_revoke_apps(args.revoke_apps) {
        Ok(apps) => apps,
        Err(err_res) => return *err_res,
    };
    if requested_apps.is_empty() && revoke_apps.is_empty() {
        return invalid_params("Provide at least one application in apps or revokeApps.");
    }
    let revoke_keys: HashSet<String> = revoke_apps.iter().map(|a| app_key(&a.app)).collect();
    if let Some(overlap) = requested_apps
        .iter()
        .find(|a| revoke_keys.contains(&app_key(&a.app)))
    {
        return invalid_params(format!(
            "Application '{}' cannot appear in both apps and revokeApps.",
            overlap.app
        ));
    }

    if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
        return err_res;
    }
    if let Err(err_res) = check_cua_available(host) {
        return err_res;
    }

    // Check for prior denial on requested apps before mutating any revocations.
    for app in &requested_apps {
        if matches!(
            current_app_answer(host, caller, &app.app).await,
            Some(AppAnswer::Deny)
        ) {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "app_denied",
                format!("Computer use for '{}' was declined in this run.", app.app),
                false,
            );
        }
    }

    let mut revoked = Vec::new();
    {
        // Hold the run fence across revocations (and verify active run on every update).
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        if let Some(desk) = host.cua_desk().cloned() {
            for app in &revoke_apps {
                let desk_clone = desk.clone();
                let tid = caller.thread_id.clone();
                let app_name = app.app.clone();
                match tokio::task::spawn_blocking(move || desk_clone.revoke(&tid, &app_name)).await
                {
                    Ok(Ok(_)) => revoked.push(app.app.clone()),
                    Ok(Err(err)) => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "cua_revoke_failed",
                            format!("Failed to revoke computer use for '{}': {err:?}", app.app),
                            true,
                        );
                    }
                    Err(join_err) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "internal",
                            format!("Computer use revoke task failed: {join_err}"),
                            true,
                        );
                    }
                }
            }
        } else {
            for app in &revoke_apps {
                let host_clone = host.clone();
                let tid = caller.thread_id.clone();
                let run_id = caller.run_id.clone();
                let app_clone = app.clone();
                match tokio::task::spawn_blocking(move || {
                    revoke_app_without_desk(&host_clone, &tid, &run_id, &app_clone)
                })
                .await
                {
                    Ok(Ok(())) => revoked.push(app.app.clone()),
                    Ok(Err(err)) => {
                        return SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "cua_revoke_failed",
                            format!("Failed to revoke computer use for '{}': {err}", app.app),
                            true,
                        );
                    }
                    Err(join_err) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "internal",
                            format!("Computer use revoke task failed: {join_err}"),
                            true,
                        );
                    }
                }
            }
        }
    }

    let always_allowed = current_always_allowed(host, &caller.thread_id).await;
    let always_keys: HashSet<String> = always_allowed.iter().map(|a| app_key(a)).collect();
    let person_started = caller_person_started(host, caller).await;
    let full_access_thread = is_full_access_user_thread(host, &caller.thread_id);
    let full_access = person_started && full_access_thread;

    if requested_apps.is_empty() {
        return SurfaceResult::ok(json!({
            "updated": true,
            "revokedApps": revoked,
            "allowedApps": always_allowed,
            "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
        }));
    }

    if full_access {
        let fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        for app in &requested_apps {
            if matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::Deny)
            ) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
        }
        let still_full_access = caller_person_started(host, caller).await
            && host.store().card(&caller.thread_id).is_some_and(|card| {
                !host.card_in_plan_mode(&card)
                    && card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
            });
        if still_full_access {
            return SurfaceResult::ok(json!({
                "updated": true,
                "revokedApps": revoked,
                "allowedApps": always_allowed,
                "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
            }));
        }
        drop(fenced);
    }

    let mut needs_approval = Vec::new();
    let mut mention_admitted_update = Vec::new();
    for app in &requested_apps {
        match current_app_answer(host, caller, &app.app).await {
            Some(AppAnswer::Deny) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
            Some(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow) => {}
            None if full_access => {}
            None if full_access_thread
                && current_thread_mentioned_app(host, &caller.thread_id, &app.app).await =>
            {
                mention_admitted_update.push(app.clone());
            }
            None if person_started && always_keys.contains(&app_key(&app.app)) => {}
            None => needs_approval.push(app.clone()),
        }
    }
    if needs_approval.is_empty() && !mention_admitted_update.is_empty() {
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(err_res) = check_plan_mode(host, caller, "Computer use") {
            return err_res;
        }
        if let Err(err_res) = check_cua_available(host) {
            return err_res;
        }
        for app in &requested_apps {
            if matches!(
                current_app_answer(host, caller, &app.app).await,
                Some(AppAnswer::Deny)
            ) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "app_denied",
                    format!("Computer use for '{}' was declined in this run.", app.app),
                    false,
                );
            }
        }
        let still_fa = is_full_access_user_thread(host, &caller.thread_id);
        for app in &mention_admitted_update {
            if !still_fa || !current_thread_mentioned_app(host, &caller.thread_id, &app.app).await {
                needs_approval.push(app.clone());
            }
        }
    }

    if !needs_approval.is_empty() {
        return match open_cua_app_approvals(host, caller, &needs_approval, None, None, None).await {
            Ok(CuaApprovalProgress::AllApproved) => SurfaceResult::ok(json!({
                "updated": true,
                "revokedApps": revoked,
                "allowedApps": always_allowed,
                "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
            })),
            Ok(CuaApprovalProgress::Pending {
                first_request_id,
                title,
            }) => SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: first_request_id.to_string(),
                    approval: None,
                    kind: "approval".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at: None,
                    target_path: "computer_use.update".to_owned(),
                },
                next: None,
                cell_abort: None,
            },
            Err(err_res) => err_res,
        };
    }

    // Re-verify the run fence before returning updated: true for requested apps (including
    // FullAccess / already-allowed grants) so an ended/stale run is always refused.
    if !requested_apps.is_empty() {
        let _fenced = match host.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
    }

    SurfaceResult::ok(json!({
        "updated": true,
        "revokedApps": revoked,
        "allowedApps": always_allowed,
        "servesComputerUseApps": WsHost::serves_computer_use_apps(host),
    }))
}
