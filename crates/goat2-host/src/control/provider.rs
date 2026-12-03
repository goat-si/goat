//! Control-plane handlers for `provider.set_enabled`, `provider.set_default`, and `provider.check`.

use goat2_contracts::{
    ClientFrame, ModelSelection, ProviderConfigPatch, ProviderInstanceId, ServerProviderEntry,
};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, ProviderCheckArgs, ProviderSetDefaultArgs, ProviderSetEnabledArgs,
    ProviderUpdateArgs, SurfaceResult, WsHost,
};
use crate::core::Host;

/// Validates a provider instance id: 1..=64 ASCII chars, starts with an ASCII letter,
/// followed by ASCII alphanumeric, `_`, or `-`.
pub(crate) fn validate_instance_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn provider_summary(host: &Host, entry: &ServerProviderEntry) -> Value {
    let mut value = json!({
        "instanceId": entry.instance_id,
        "driver": entry.driver,
        "displayName": entry.display_name,
        "enabled": entry.enabled,
        "status": entry.probe.status,
        "installed": entry.probe.installed,
        "authStatus": entry.probe.auth.status,
        "modelCount": entry.probe.models.len(),
        "checkedAt": entry.probe.checked_at,
        "message": entry.probe.message,
    });
    crate::control::redact_host_value(host, &mut value);
    value
}

#[allow(clippy::result_large_err)]
/// Callers wait for the first list with providers_ready BEFORE taking the write fence (the
/// thread's actor takes the same fence to end a run or stop a screen cell), then look up here.
fn lookup_provider(host: &Host, instance_id: &str) -> Result<ServerProviderEntry, SurfaceResult> {
    let Some(entries) = host.inner.providers.current() else {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "providers_unavailable",
            "Provider checks are still running; call again in a minute.",
            true,
        ));
    };
    entries
        .into_iter()
        .find(|entry| entry.instance_id.as_str() == instance_id)
        .ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::NotFound,
                "provider_not_found",
                format!("Provider instance '{instance_id}' was not found."),
                false,
            )
        })
}

/// `provider.set_enabled`: enable or disable an existing provider instance while preserving
/// its driver, agent id, display name, config, and secrets.
pub(crate) async fn set_enabled(
    host: &Host,
    caller: &Caller,
    args: ProviderSetEnabledArgs,
) -> SurfaceResult {
    const PATH: &str = "provider.set_enabled";

    if !validate_instance_id(&args.instance_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_instance_id",
            "instanceId must start with a letter and use only letters, digits, '_' or '-' (1 to 64 characters).",
            false,
        );
    }

    // A headless host starts its first probes here; never wait under the fence.
    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let entry = match lookup_provider(host, &args.instance_id) {
        Ok(entry) => entry,
        Err(res) => return res,
    };

    let frame = ClientFrame::SetProviderInstance {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        instance_id: entry.instance_id.clone(),
        driver: entry.driver.clone(),
        acp_agent_id: entry.acp_agent_id.clone(),
        enabled: args.enabled,
        display_name: entry.display_name.clone(),
        config: ProviderConfigPatch::default(),
        environment: Vec::new(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let mut out = json!({
        "instanceId": args.instance_id,
        "enabled": args.enabled,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `provider.update`: update an existing provider instance's enabled state and/or Code Mode
/// setting (`auto` or `off`) while preserving its driver, agent id, display name, and secrets.
pub(crate) async fn update(
    host: &Host,
    caller: &Caller,
    args: ProviderUpdateArgs,
) -> SurfaceResult {
    const PATH: &str = "provider.update";

    if !validate_instance_id(&args.instance_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_instance_id",
            "instanceId must start with a letter and use only letters, digits, '_' or '-' (1 to 64 characters).",
            false,
        );
    }
    if args.enabled.is_none() && args.code_mode.is_none() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "at least one of enabled or codeMode must be provided.",
            false,
        );
    }

    // A headless host starts its first probes here; never wait under the fence.
    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let entry = match lookup_provider(host, &args.instance_id) {
        Ok(entry) => entry,
        Err(res) => return res,
    };

    let next_enabled = args.enabled.unwrap_or(entry.enabled);
    let mut config = ProviderConfigPatch::default();
    if let Some(mode) = args.code_mode {
        let val = match mode {
            goat2_contracts::ProviderCodeMode::Auto => "auto",
            goat2_contracts::ProviderCodeMode::Off => "off",
        };
        config.0.insert(
            crate::providers::settings::CODE_MODE.to_owned(),
            Some(val.to_owned()),
        );
    }

    let frame = ClientFrame::SetProviderInstance {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        instance_id: entry.instance_id.clone(),
        driver: entry.driver.clone(),
        acp_agent_id: entry.acp_agent_id.clone(),
        enabled: next_enabled,
        display_name: entry.display_name.clone(),
        config,
        environment: Vec::new(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let effective_code_mode = args
        .code_mode
        .or(entry.code_mode)
        .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
    let mut out = json!({
        "instanceId": args.instance_id,
        "enabled": next_enabled,
        "codeMode": effective_code_mode,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `provider.set_default`: enable a provider instance and update `textGenerationModelSelection`.
pub(crate) async fn set_default(
    host: &Host,
    caller: &Caller,
    args: ProviderSetDefaultArgs,
) -> SurfaceResult {
    const PATH: &str = "provider.set_default";

    if !validate_instance_id(&args.instance_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_instance_id",
            "instanceId must start with a letter and use only letters, digits, '_' or '-' (1 to 64 characters).",
            false,
        );
    }
    let explicit_model = match args.model.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_model",
                    "model must be a non-empty string when provided.",
                    false,
                );
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };

    // A headless host starts its first probes here; never wait under the fence.
    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let entry = match lookup_provider(host, &args.instance_id) {
        Ok(entry) => entry,
        Err(res) => return res,
    };

    let enable_frame = ClientFrame::SetProviderInstance {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(
            caller,
            PATH,
            &format!("{}:enable", args.client_request_id),
        ),
        instance_id: entry.instance_id.clone(),
        driver: entry.driver.clone(),
        acp_agent_id: entry.acp_agent_id.clone(),
        enabled: true,
        display_name: entry.display_name.clone(),
        config: ProviderConfigPatch::default(),
        environment: Vec::new(),
    };
    if let Err(error) = WsHost::command(host, enable_frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let model = match explicit_model {
        Some(model) => model,
        None => {
            let pick = |e: &ServerProviderEntry| {
                e.probe
                    .models
                    .iter()
                    .find(|m| m.is_default == Some(true) && m.is_legacy != Some(true))
                    .or_else(|| e.probe.models.iter().find(|m| m.is_legacy != Some(true)))
                    .or_else(|| e.probe.models.first())
                    .map(|m| m.slug.clone())
            };
            let candidate = pick(&entry);
            let candidate = if candidate.is_some() {
                candidate
            } else {
                // Re-enabled providers have an empty probe until refreshed.
                let refresh_frame = ClientFrame::RefreshProviders {
                    cwd: None,
                    req_id: "mcp".to_owned(),
                    client_request_id: crate::control::command_key(
                        caller,
                        PATH,
                        &format!("{}:refresh", args.client_request_id),
                    ),
                    instance_id: Some(entry.instance_id.clone()),
                    refresh_models: Some(false),
                };
                if let Err(error) = WsHost::command(host, refresh_frame).await {
                    return crate::control::command_error_to_surface(host, error);
                }
                match lookup_provider(host, &args.instance_id) {
                    Ok(refreshed) => pick(&refreshed),
                    Err(res) => return res,
                }
            };
            match candidate {
                Some(slug) => slug,
                None => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "model_required",
                        format!(
                            "Provider '{}' has no discovered models; specify a model explicitly.",
                            args.instance_id
                        ),
                        false,
                    );
                }
            }
        }
    };

    let selection = ModelSelection {
        instance_id: entry.instance_id.clone(),
        model: model.clone(),
        options: None,
    };
    let update_frame = ClientFrame::UpdateSettings {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(
            caller,
            PATH,
            &format!("{}:default", args.client_request_id),
        ),
        goat_bot_alerts: None,
        storage_cleanup: None,
        worktree_cleanup: None,
        snooze_presets: None,
        snooze_limited_threads: None,
        auto_resume_limited_threads: None,
        keep_awake_while_agents_work: None,
        computer_use_enabled: None,
        show_agent_cursor: None,
        cursor_name_label: None,
        cursor_window_border: None,
        new_worktrees_start_from_origin: None,
        text_generation_model_selection: Some(selection.clone()),
        thread_title_instructions: None,
        disabled_global_skills: None,
        agent_tool_listing: None,
        enable_agent_theme_writes: None,
        disabled_built_in_skills: None,
        memory_enabled: None,
        memory_sync_enabled: None,
        memory_episodic_retention: None,
        memory_dream_enabled: None,
        memory_dream_require_l1_approval: None,
        memory_semantic_enabled: None,
    };
    if let Err(error) = WsHost::command(host, update_frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let mut out = json!({
        "instanceId": selection.instance_id,
        "model": selection.model,
        "textGenerationModelSelection": selection,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `provider.check`: refresh provider probes via `RefreshProviders` and return a redacted summary.
pub(crate) async fn check(host: &Host, caller: &Caller, args: ProviderCheckArgs) -> SurfaceResult {
    const PATH: &str = "provider.check";

    if let Some(ref id) = args.instance_id
        && !validate_instance_id(id)
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_instance_id",
            "instanceId must start with a letter and use only letters, digits, '_' or '-' (1 to 64 characters).",
            false,
        );
    }

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let frame = ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        instance_id: args.instance_id.as_deref().map(ProviderInstanceId::from),
        refresh_models: args.refresh_models,
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let providers: Vec<Value> = host
        .inner
        .providers
        .current()
        .unwrap_or_default()
        .iter()
        .filter(|entry| {
            args.instance_id
                .as_deref()
                .is_none_or(|id| entry.instance_id.as_str() == id)
        })
        .map(|entry| provider_summary(host, entry))
        .collect();
    SurfaceResult::ok(json!({ "providers": providers }))
}
