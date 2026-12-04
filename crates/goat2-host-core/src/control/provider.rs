//! Control-plane handlers for `provider.set_enabled`, `provider.update`, `provider.set_default`,
//! and `provider.check` (local or routed over Pen 2 `PeerRpcBody::UiSettings`).

use goat2_contracts::{
    ClientFrame, ModelSelection, ProviderConfigPatch, ProviderInstanceId, ServerProviderEntry,
};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, ProviderCheckArgs, ProviderSetDefaultArgs, ProviderSetEnabledArgs,
    ProviderUpdateArgs, SurfaceResult, WsHost,
};
use crate::core::Host;

// `validate_instance_id` lives in goat2-host-ports (PART_HOT Wave 2 W2-ports): the settings validators use it.
pub(crate) use goat2_host_ports::control::provider::validate_instance_id;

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
fn find_provider_entry(
    entries: Vec<ServerProviderEntry>,
    instance_id: &str,
) -> Result<ServerProviderEntry, SurfaceResult> {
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
    find_provider_entry(entries, instance_id)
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
    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };

    if let Some(remote) = target {
        let gate_target = super::remote_settings::gate_target(&remote);
        let _fenced = match crate::control::gate::fence_and_authorize_write(
            host,
            caller,
            PATH,
            Some(&gate_target),
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let (enabled, _, machine) = match super::remote_settings::patch_remote_provider_instance(
            host,
            &remote,
            crate::control::command_key(caller, PATH, &args.client_request_id),
            ProviderInstanceId::new(args.instance_id.clone()),
            Some(args.enabled),
            None,
        )
        .await
        {
            Ok(res) => res,
            Err(res) => return res,
        };
        let mut out = json!({
            "machine": machine,
            "instanceId": args.instance_id,
            "enabled": enabled,
        });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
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
        machine: None,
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
    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };

    let build_config = || {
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
        config
    };

    if let Some(remote) = target {
        let gate_target = super::remote_settings::gate_target(&remote);
        let _fenced = match crate::control::gate::fence_and_authorize_write(
            host,
            caller,
            PATH,
            Some(&gate_target),
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let (next_enabled, effective_code_mode, machine) =
            match super::remote_settings::patch_remote_provider_instance(
                host,
                &remote,
                crate::control::command_key(caller, PATH, &args.client_request_id),
                ProviderInstanceId::new(args.instance_id.clone()),
                args.enabled,
                args.code_mode,
            )
            .await
            {
                Ok(res) => res,
                Err(res) => return res,
            };
        let mut out = json!({
            "machine": machine,
            "instanceId": args.instance_id,
            "enabled": next_enabled,
            "codeMode": effective_code_mode,
        });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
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
    let frame = ClientFrame::SetProviderInstance {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        instance_id: entry.instance_id.clone(),
        driver: entry.driver.clone(),
        acp_agent_id: entry.acp_agent_id.clone(),
        enabled: next_enabled,
        display_name: entry.display_name.clone(),
        config: build_config(),
        environment: Vec::new(),
        machine: None,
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

fn pick_default_model(e: &ServerProviderEntry) -> Option<String> {
    e.probe
        .models
        .iter()
        .find(|m| m.is_default == Some(true) && m.is_legacy != Some(true))
        .or_else(|| e.probe.models.iter().find(|m| m.is_legacy != Some(true)))
        .or_else(|| e.probe.models.first())
        .map(|m| m.slug.clone())
}

fn default_selection_update_frame(
    client_request_id: String,
    selection: ModelSelection,
) -> ClientFrame {
    ClientFrame::UpdateSettings {
        req_id: "mcp".to_owned(),
        client_request_id,
        goat_bot_alerts: None,
        storage_cleanup: None,
        worktree_cleanup: None,
        snooze_presets: None,
        snooze_limited_threads: None,
        auto_resume_limited_threads: None,
        sidebar_auto_settle_on_merge: None,
        sidebar_auto_settle_keep_pull_requests: None,
        keep_awake_while_agents_work: None,
        computer_use_enabled: None,
        show_agent_cursor: None,
        cursor_name_label: None,
        cursor_window_border: None,
        new_worktrees_start_from_origin: None,
        text_generation_model_selection: Some(selection),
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
        machine: None,
    }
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
    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };

    if let Some(remote) = target {
        let (entries, actual_machine) =
            match super::remote_settings::fetch_remote_providers(host, &remote).await {
                Ok(res) => res,
                Err(res) => return res,
            };
        let entry = match find_provider_entry(entries, &args.instance_id) {
            Ok(entry) => entry,
            Err(res) => return res,
        };
        let gate_target = super::remote_settings::gate_target(&actual_machine);
        let _fenced = match crate::control::gate::fence_and_authorize_write(
            host,
            caller,
            PATH,
            Some(&gate_target),
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let wrap_after_partial_enable = |res: SurfaceResult,
                                         default_write_attempted: bool|
         -> SurfaceResult {
            let SurfaceResult::Error { mut error } = res else {
                return res;
            };
            let label = super::remote_settings::safe_machine_label(&actual_machine);
            let cause_reason = error.reason.clone();
            let class = goat2_host_ports::mcp::failure_classes::class_of(&error.reason);
            let default_outcome_unknown = default_write_attempted
                && (error.code == ErrorCode::UnknownOutcome
                    || error.reason == "unknown_outcome"
                    || error.code == ErrorCode::Timeout);
            // Enable has already succeeded on the remote machine; never return a nothing-ran or
            // key-releasing failure class that would let MCP release the caller's clientRequestId.
            if let Some(fc) = class
                && (fc.nothing_ran || fc.releases_key)
            {
                let transient = matches!(
                    fc.code,
                    ErrorCode::Unavailable
                        | ErrorCode::Timeout
                        | ErrorCode::ResourceExhausted
                        | ErrorCode::Internal
                );
                if transient {
                    error.code = ErrorCode::Unavailable;
                    error.reason = "host_unavailable".to_owned();
                    error.retryable = false;
                } else {
                    error.code = ErrorCode::FailedPrecondition;
                    error.reason = "remote_refused".to_owned();
                    error.retryable = false;
                }
            }
            error.message = if default_outcome_unknown {
                format!(
                    "Provider '{}' was enabled on {label}, and setting it as the default has an unknown outcome: {}",
                    entry.instance_id.as_str(),
                    error.message
                )
            } else {
                format!(
                    "Provider '{}' was enabled on {label}, but setting it as the default did not complete: {}",
                    entry.instance_id.as_str(),
                    error.message
                )
            };
            let default_updated: Value = if default_outcome_unknown {
                json!("unknown")
            } else {
                json!(false)
            };
            let mut details = json!({
                "partialSideEffect": true,
                "enabledApplied": true,
                "defaultUpdated": default_updated,
                "instanceId": entry.instance_id.as_str(),
                "machine": actual_machine,
                "cause": cause_reason,
            });
            crate::control::redact_host_value(host, &mut details);
            error.details = Some(details);
            SurfaceResult::Error { error }
        };

        let mut enabled_applied = false;
        if !entry.enabled {
            if let Err(res) = super::remote_settings::patch_remote_provider_instance(
                host,
                &actual_machine,
                crate::control::command_key(
                    caller,
                    PATH,
                    &format!("{}:enable", args.client_request_id),
                ),
                entry.instance_id.clone(),
                Some(true),
                None,
            )
            .await
            {
                return res;
            }
            enabled_applied = true;
        }
        let maybe_wrap = |res: SurfaceResult, default_write_attempted: bool| {
            if enabled_applied {
                wrap_after_partial_enable(res, default_write_attempted)
            } else {
                res
            }
        };
        let model = match explicit_model {
            Some(model) => model,
            None => {
                let candidate = match pick_default_model(&entry) {
                    Some(slug) => Some(slug),
                    None => {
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
                            machine: None,
                        };
                        let (refreshed, _) = match super::remote_settings::refresh_remote_providers(
                            host,
                            &actual_machine,
                            refresh_frame,
                        )
                        .await
                        {
                            Ok(res) => res,
                            Err(res) => return maybe_wrap(res, false),
                        };
                        match find_provider_entry(refreshed, &args.instance_id) {
                            Ok(refreshed_entry) => pick_default_model(&refreshed_entry),
                            Err(res) => return maybe_wrap(res, false),
                        }
                    }
                };
                match candidate {
                    Some(slug) => slug,
                    None => {
                        return maybe_wrap(
                            SurfaceResult::err(
                                ErrorCode::InvalidRequest,
                                "model_required",
                                format!(
                                    "Provider '{}' has no discovered models; specify a model explicitly.",
                                    args.instance_id
                                ),
                                false,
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
        let update_frame = default_selection_update_frame(
            crate::control::command_key(
                caller,
                PATH,
                &format!("{}:default", args.client_request_id),
            ),
            selection.clone(),
        );
        let (_, machine) =
            match super::remote_settings::call_remote(host, &actual_machine, update_frame).await {
                Ok(res) => res,
                Err(res) => return maybe_wrap(res, true),
            };
        let mut out = json!({
            "machine": machine,
            "instanceId": selection.instance_id,
            "model": selection.model,
            "textGenerationModelSelection": selection,
        });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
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
        machine: None,
    };
    if let Err(error) = WsHost::command(host, enable_frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let model = match explicit_model {
        Some(model) => model,
        None => {
            let candidate = if let Some(slug) = pick_default_model(&entry) {
                Some(slug)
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
                    machine: None,
                };
                if let Err(error) = WsHost::command(host, refresh_frame).await {
                    return crate::control::command_error_to_surface(host, error);
                }
                match lookup_provider(host, &args.instance_id) {
                    Ok(refreshed) => pick_default_model(&refreshed),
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
<<<<<<< 405a7c598feb85ae953bf6da96f0b772dc29d37b
    let update_frame = default_selection_update_frame(
        crate::control::command_key(caller, PATH, &format!("{}:default", args.client_request_id)),
        selection.clone(),
    );
=======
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
        automatic_runtime_updates: None,
        automatic_server_updates: None,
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
>>>>>>> aee0f18ef9e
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
    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };

    let gate_target = target.as_ref().map(super::remote_settings::gate_target);
    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        gate_target.as_deref(),
    )
    .await
    {
        Ok(guard) => guard,
        Err(res) => return res,
    };

    let frame = ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        instance_id: args.instance_id.as_deref().map(ProviderInstanceId::from),
        refresh_models: args.refresh_models,
        machine: None,
    };

    if let Some(remote) = target {
        let (entries, actual_machine) =
            match super::remote_settings::refresh_remote_providers(host, &remote, frame).await {
                Ok(res) => res,
                Err(res) => return res,
            };
        let providers: Vec<Value> = entries
            .iter()
            .filter(|entry| {
                args.instance_id
                    .as_deref()
                    .is_none_or(|id| entry.instance_id.as_str() == id)
            })
            .map(|entry| provider_summary(host, entry))
            .collect();
        return SurfaceResult::ok(json!({
            "machine": actual_machine,
            "providers": providers,
        }));
    }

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
