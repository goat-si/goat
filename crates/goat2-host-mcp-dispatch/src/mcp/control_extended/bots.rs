//! `bot.list`, `bot.read`, `bot.create` and `bot.update` host handlers.

use super::*;

// ------------------------------------------------------------------ 2. bot.*

pub(super) fn handle_bot_list(host: &Host, args: Value) -> SurfaceResult {
    let args: BotListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let role_filter = match args.role.as_deref() {
        None => None,
        Some("main") => Some(BotRole::Main),
        Some("member") => Some(BotRole::Member),
        Some(_) => return invalid_params("role must be 'main' or 'member'"),
    };

    let bots: Vec<_> = host
        .roster_bots()
        .into_iter()
        .filter(|bot| role_filter.is_none_or(|role| bot.role == role))
        .collect();
    let total = bots.len();
    let mut out = json!({
        "bots": bots,
        "total": total,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

pub(super) fn handle_bot_read(host: &Host, args: Value) -> SurfaceResult {
    let args: BotReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_id(&args.bot_id) {
        return invalid_params("botId must be a non-empty string");
    }
    let bot_id = BotId::new(args.bot_id.trim());
    let Some(bot) = host.roster_bot(&bot_id) else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "bot_not_found",
            format!(
                "Bot '{}' was not found.",
                crate::secrets::redact::redact_text(bot_id.as_str())
            ),
            false,
        );
    };
    let mut out = json!({ "bot": bot });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

#[allow(clippy::result_large_err)] // -- SurfaceResult refusals are large; moved verbatim from control_extended.rs
pub(super) fn validate_host_model_selection(
    host: &Host,
    selection: &ModelSelection,
) -> Result<(), SurfaceResult> {
    if let Err(msg) = validate_model_selection_syntax(selection) {
        return Err(invalid_params(msg));
    }
    let instance_id = selection.instance_id.as_str();
    if let Err(violation) = host
        .provider_registry()
        .check_model_provider_allowed(instance_id)
    {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            crate::providers::ERR_MODEL_PROVIDER_NOT_ALLOWED,
            violation.message,
            false,
        ));
    }
    match host.provider_registry().instance(instance_id) {
        None => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_model_selection",
                format!(
                    "Provider instance '{}' was not found.",
                    crate::secrets::redact::redact_text(instance_id)
                ),
                false,
            ));
        }
        Some(instance) if !instance.enabled => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_model_selection",
                format!("Provider instance '{instance_id}' is disabled."),
                false,
            ));
        }
        Some(_) => {}
    }
    if let Some(other) = host
        .provider_registry()
        .model_elsewhere(instance_id, &selection.model)
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_model_selection",
            format!(
                "Model '{}' belongs to provider '{}'; choose a model for '{}'.",
                crate::secrets::redact::redact_text(&selection.model),
                other,
                instance_id
            ),
            false,
        ));
    }
    Ok(())
}

pub(super) async fn handle_bot_create(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "bot.create";

    let args: BotCreateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_client_request_id(&args.client_request_id) {
        return invalid_params("clientRequestId is required");
    }
    if let Err(msg) = validate_bot_name(&args.name) {
        return invalid_params(msg);
    }
    if let Some(ref purpose) = args.purpose
        && let Err(msg) = validate_bot_purpose(purpose)
    {
        return invalid_params(msg);
    }
    if let Some(ref instructions) = args.instructions
        && let Err(msg) = validate_bot_instructions(instructions)
    {
        return invalid_params(msg);
    }

    let gate_target = bot_create_gate_target(&args);

    let face = match args.face {
        Some(face) => {
            if let Err(res) = validate_bot_face(&face, None) {
                return res;
            }
            face
        }
        None => BotFace {
            shape: DEFAULT_BOT_FACE_SHAPE.to_owned(),
            color: DEFAULT_BOT_FACE_COLOR.to_owned(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
    };

    let model_selection = match args.default_model_selection {
        Some(sel) => {
            if let Err(res) = validate_host_model_selection(host, &sel) {
                return res;
            }
            sel
        }
        None => crate::bot::registry::initial_main_bot_selection(host),
    };

    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(gate_target.as_str()),
    )
    .await
    {
        Ok(guard) => guard,
        Err(res) => return res,
    };

    let frame = ClientFrame::CreateBot {
        runtime_mode: None,
        final_confirm: None,
        machine: None,
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        name: args.name.trim().to_owned(),
        purpose: args.purpose.unwrap_or_default(),
        face,
        model_selection,
        approved_fallbacks: None,
    };

    let created = match WsHost::command(host, frame).await {
        Ok(val) => val,
        Err(error) => return crate::control::command_error_to_surface(host, error),
    };

    let Some(bot_id) = created.bot_id else {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "bot_create_failed",
            "Host did not return a bot identifier after creating the bot.",
            false,
        );
    };

    let profile = if let Some(instructions) = args.instructions
        && !instructions.trim().is_empty()
    {
        // Creation and the optional instruction patch have independent receipts.
        // The latter must recheck membership and protect its own durable revision.
        let patch = ClientFrame::UpdateBot {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            machine: None,
            req_id: "mcp".to_owned(),
            client_request_id: crate::control::command_key(
                caller,
                "bot.create.instructions",
                &args.client_request_id,
            ),
            bot_id: bot_id.clone(),
            instructions: Some(instructions),
            name: None,
            purpose: None,
            face: None,
            tools: None,
            connectors: None,
            default_model_selection: None,
            exclude_shared_memory: None,
            capabilities: None,
            approved_fallbacks: None,
            runtime_mode: None,
            final_confirm: None,
            expected_pool_owner: None,
        };
        match WsHost::command(host, patch)
            .await
            .map(|_| host.roster_bot(&bot_id))
        {
            Ok(Some(updated)) => updated,
            Ok(None) => {
                return SurfaceError::new(
                    ErrorCode::NotFound,
                    "bot_not_found",
                    format!(
                        "Created bot '{bot_id}' could not be reloaded to apply instructions; reconcile with bot.read or bot.update."
                    ),
                    false,
                )
                .with_details(json!({
                    "botId": bot_id,
                    "created": true,
                    "instructionsApplied": false,
                }))
                .into();
            }
            Err(err) => {
                return SurfaceError::new(
                    ErrorCode::Internal,
                    "bot_update_failed",
                    format!(
                        "Created bot '{bot_id}', but persisting instructions failed: {}. Use bot.update with this botId instead of retrying bot.create.",
                        crate::control::redact_host_text(host, &err.message)
                    ),
                    false,
                )
                .with_details(json!({
                    "botId": bot_id,
                    "created": true,
                    "instructionsApplied": false,
                }))
                .into();
            }
        }
    } else {
        match host.roster_bot(&bot_id) {
            Some(bot) => bot,
            None => {
                return SurfaceError::new(
                    ErrorCode::NotFound,
                    "bot_not_found",
                    format!("Created bot '{bot_id}' could not be reloaded."),
                    false,
                )
                .with_details(json!({
                    "botId": bot_id,
                    "created": true,
                    "instructionsApplied": false,
                }))
                .into();
            }
        }
    };

    let mut out = json!({
        "bot": profile,
        "instructionsApplied": true,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// A runtime mode is approval UX, never a way up: an agent may give a bot at most the mode its own
/// thread runs with (as `task.create` refuses a broader child), and an unknown one never (#4407).
/// Runs before the bot.write approval card opens and again in the handler.
#[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
pub(super) fn check_bot_update_runtime_mode(
    host: &Host,
    caller: &Caller,
    mode: Option<&goat2_contracts::RuntimeMode>,
) -> Result<(), SurfaceResult> {
    let Some(mode) = mode else {
        return Ok(());
    };
    if matches!(mode, goat2_contracts::RuntimeMode::Unknown(_)) {
        return Err(invalid_params(format!(
            "unknown runtimeMode {}",
            mode.as_str()
        )));
    }
    let caller_mode = host
        .store()
        .card(&caller.thread_id)
        .map(|card| card.engine.runtime_mode);
    if caller_mode
        .as_ref()
        .is_none_or(|limit| crate::bot::routing::exceeds(limit, mode))
    {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "runtime_mode_escalation_denied",
            format!(
                "Bot runtime mode {} is broader than this thread's mode {}.",
                mode.as_str(),
                caller_mode
                    .as_ref()
                    .map_or("unknown", goat2_contracts::RuntimeMode::as_str)
            ),
            false,
        ));
    }
    Ok(())
}

pub(super) async fn handle_bot_update(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "bot.update";

    let args: BotUpdateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if !valid_client_request_id(&args.client_request_id) {
        return invalid_params("clientRequestId is required");
    }
    if !valid_id(&args.bot_id) {
        return invalid_params("botId must be a non-empty string");
    }
    if args.is_empty_patch() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "empty_patch",
            "bot.update requires at least one field to update.",
            false,
        );
    }
    if let Some(ref name) = args.name
        && let Err(msg) = validate_bot_name(name)
    {
        return invalid_params(msg);
    }
    if let Some(ref purpose) = args.purpose
        && let Err(msg) = validate_bot_purpose(purpose)
    {
        return invalid_params(msg);
    }
    if let Some(ref instructions) = args.instructions
        && let Err(msg) = validate_bot_instructions(instructions)
    {
        return invalid_params(msg);
    }

    let bot_id = BotId::new(args.bot_id.trim());
    let Some(target) = host.roster_bot(&bot_id) else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "bot_not_found",
            format!(
                "Bot '{}' was not found.",
                crate::secrets::redact::redact_text(bot_id.as_str())
            ),
            false,
        );
    };

    // Protect Main Bot and face allowlist invariants before mutating host state.
    if let Some(ref face) = args.face {
        if let Err(res) = validate_bot_face(face, None) {
            return res;
        }
        if target.role == BotRole::Main
            && crate::bot::registry::face_for(&target.role, face.clone()) != target.face
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "The main bot's face cannot be changed.",
                false,
            );
        }
    }

    if let Some(ref sel) = args.default_model_selection
        && let Err(res) = validate_host_model_selection(host, sel)
    {
        return res;
    }
    let gate_target = bot_update_gate_target(&args);

    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(gate_target.as_str()),
    )
    .await
    {
        Ok(guard) => guard,
        Err(res) => return res,
    };
    // Checked again once the person approved (the card names the mode) and right before the
    // change: the caller's own mode may have been lowered meanwhile.
    if let Err(refused) = check_bot_update_runtime_mode(host, caller, args.runtime_mode.as_ref()) {
        return refused;
    }

    let frame = ClientFrame::UpdateBot {
        default_work_machine_id: args.default_work_machine_id,
        fast_routing: None,
        cache_policy: None,
        machine: None,
        tools: None,
        connectors: None,
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        bot_id: bot_id.clone(),
        name: args.name.map(|n| n.trim().to_owned()),
        purpose: args.purpose,
        face: args.face,
        default_model_selection: args.default_model_selection,
        instructions: args.instructions,
        exclude_shared_memory: None,
        capabilities: None,
        approved_fallbacks: None,
        runtime_mode: args.runtime_mode,
        final_confirm: None,
        expected_pool_owner: None,
    };

    let updated = match WsHost::command(host, frame).await {
        Ok(val) => val,
        Err(error) => return crate::control::command_error_to_surface(host, error),
    };

    let Some(profile) = updated.bot.map(|b| *b).or_else(|| host.roster_bot(&bot_id)) else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "bot_not_found",
            format!("Bot '{bot_id}' was not found after update."),
            false,
        );
    };

    let mut out = json!({ "bot": profile });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
