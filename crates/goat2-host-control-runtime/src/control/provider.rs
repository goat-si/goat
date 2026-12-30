//! Control-plane handlers for `provider.set_enabled`, `provider.update`, `provider.set_default`,
//! and `provider.check` (local or routed over Pen 2 `PeerRpcBody::UiSettings`).

use goat2_contracts::{
    ClientFrame, ModelSelection, ProviderCodeMode, ProviderConfigPatch, ProviderInstanceId,
    ServerProviderEntry,
};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, ProviderCheckArgs, ProviderSetDefaultArgs, ProviderSetEnabledArgs,
    ProviderUpdateArgs, SurfaceResult, WsHost,
};
use crate::core::Host;

use super::accounts;
use goat2_host_ports::mcp::provider_lifecycle::aside_thread_mcp_gate_target;

// `validate_instance_id` lives in goat2-host-ports (PART_HOT Wave 2 W2-ports): the settings validators use it.
pub use goat2_host_ports::control::provider::validate_instance_id;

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
    let Some(entries) = host.provider_registry().current() else {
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
pub async fn set_enabled(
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
        create_only: false,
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

/// provider.update: change fields of an existing provider instance and keep everything else about it. The
/// account fields (displayName, paused, accountOrder) are applied first, one edit each, and need a machine
/// that takes account edits. An older one refuses them before anything changed.
pub async fn update(host: &Host, caller: &Caller, args: ProviderUpdateArgs) -> SurfaceResult {
    const PATH: &str = "provider.update";

    if !validate_instance_id(&args.instance_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_instance_id",
            "instanceId must start with a letter and use only letters, digits, '_' or '-' (1 to 64 characters).",
            false,
        );
    }
    if let Some(message) = goat2_host_ports::control::provider::update_fields_error(&args) {
        return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false);
    }
    let edits = accounts::edits_of(&args);
    let (machine, seen) = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        // An edit names its driver, which the owner's list tells.
        Ok(Some(remote)) if !edits.is_empty() => {
            let (entries, machine) =
                match super::remote_settings::fetch_remote_providers(host, &remote).await {
                    Ok(res) => res,
                    Err(res) => return res,
                };
            match find_provider_entry(entries, &args.instance_id) {
                Ok(entry) => (Some(machine), Some(entry)),
                Err(res) => return res,
            }
        }
        Ok(Some(remote)) => (Some(remote), None),
        Ok(None) => {
            // A headless host starts its first probes here; never wait under the fence.
            let _ = host
                .providers_ready(crate::providers::FIRST_LIST_WAIT)
                .await;
            (None, None)
        }
        Err(res) => return res,
    };
    if machine.is_some() && args.share_active_thread_mcp.is_some() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "shareActiveThreadMcp can be changed only by an agent on the machine that has the Aside account.",
            false,
        );
    }
    let gate_target = if args.share_active_thread_mcp == Some(true) {
        Some(aside_thread_mcp_gate_target(&args.instance_id))
    } else {
        machine.as_ref().map(super::remote_settings::gate_target)
    };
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
    let seen = match (&machine, seen) {
        (None, _) => match lookup_provider(host, &args.instance_id) {
            Ok(entry) => Some(entry),
            Err(res) => return res,
        },
        (Some(_), seen) => seen,
    };

    let instance_fields: Vec<&'static str> = [
        args.enabled.map(|_| "enabled"),
        args.code_mode.map(|_| "codeMode"),
        args.share_active_thread_mcp.map(|_| "shareActiveThreadMcp"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut progress = accounts::Progress {
        instance_id: &args.instance_id,
        machine: machine.as_ref(),
        fields: edits
            .iter()
            .map(|(field, _)| *field)
            .chain(instance_fields.iter().copied())
            .collect(),
        done: 0,
    };
    let mut out = json!({ "instanceId": args.instance_id });
    let driver = seen.as_ref().map(|e| e.driver.clone()).unwrap_or_default();
    for (field, edit) in edits {
        let key = format!("{}:{field}", args.client_request_id);
        let key = crate::control::command_key(caller, PATH, &key);
        match accounts::apply(host, machine.as_ref(), key, &driver, edit).await {
            Ok(now) => {
                let (name, value) = match field {
                    "displayName" => ("alias", json!(now.display_name)),
                    "paused" => (
                        "paused",
                        json!(now.paused.iter().any(|id| id.as_str() == args.instance_id)),
                    ),
                    _ => ("accountOrder", json!(now.order)),
                };
                out[name] = value;
                progress.done += 1;
            }
            Err(res) => return progress.stopped(host, 1, res),
        }
    }

    let (enabled, code_mode) = if instance_fields.is_empty() {
        let seen = seen.as_ref();
        (
            seen.is_none_or(|e| e.enabled),
            seen.and_then(|e| e.code_mode).unwrap_or_default(),
        )
    } else {
        // The same key as before there were account fields.
        let key = crate::control::command_key(caller, PATH, &args.client_request_id);
        let patched = match &machine {
            Some(remote) => super::remote_settings::patch_remote_provider_instance(
                host,
                remote,
                key,
                ProviderInstanceId::new(args.instance_id.clone()),
                args.enabled,
                args.code_mode,
            )
            .await
            .map(|(enabled, code_mode, _)| (enabled, code_mode)),
            None => patch_own_instance(host, key, &args).await,
        };
        match patched {
            Ok(now) => now,
            Err(res) => return progress.stopped(host, instance_fields.len(), res),
        }
    };
    out["enabled"] = json!(enabled);
    out["codeMode"] = json!(code_mode);
    if let Some(shares) = args.share_active_thread_mcp {
        out["shareActiveThreadMcp"] = json!(shares);
    }
    if let Some(machine) = &machine {
        out["machine"] = json!(machine);
    }
    crate::control::redact_host_value(host, &mut out);
    crate::providers::mcp_list::mask_emails_in(&mut out);
    SurfaceResult::ok(out)
}

/// The enabled, codeMode and shareActiveThreadMcp fields of a provider.update on this machine.
async fn patch_own_instance(
    host: &Host,
    client_request_id: String,
    args: &ProviderUpdateArgs,
) -> Result<(bool, ProviderCodeMode), SurfaceResult> {
    // Read again: the account fields of the same call may have renamed it.
    let entry = lookup_provider(host, &args.instance_id)?;
    let enabled = args.enabled.unwrap_or(entry.enabled);
    let mut config = ProviderConfigPatch::default();
    if let Some(mode) = args.code_mode {
        let value = match mode {
            ProviderCodeMode::Auto => "auto",
            ProviderCodeMode::Off => "off",
        };
        config.0.insert(
            crate::providers::settings::CODE_MODE.to_owned(),
            Some(value.to_owned()),
        );
    }
    if let Some(shares) = args.share_active_thread_mcp {
        config.0.insert(
            crate::providers::settings::ASIDE_SHARE_ACTIVE_THREAD_MCP.to_owned(),
            Some(if shares { "true" } else { "false" }.to_owned()),
        );
    }
    let frame = ClientFrame::SetProviderInstance {
        req_id: "mcp".to_owned(),
        client_request_id,
        instance_id: entry.instance_id.clone(),
        driver: entry.driver.clone(),
        acp_agent_id: entry.acp_agent_id.clone(),
        enabled,
        display_name: entry.display_name.clone(),
        config,
        environment: Vec::new(),
        create_only: false,
        machine: None,
    };
    WsHost::command(host, frame)
        .await
        .map_err(|error| crate::control::command_error_to_surface(host, error))?;
    let code_mode = args.code_mode.or(entry.code_mode).unwrap_or_default();
    Ok((enabled, code_mode))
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
    goat2_host_ports::control::settings::text_generation_update_frame(client_request_id, selection)
}

/// `provider.set_default`: enable a provider instance and update `textGenerationModelSelection`.
pub async fn set_default(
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
            let default_outcome_unknown = default_write_attempted && accounts::may_have_run(&error);
            // Enable has already succeeded on the remote machine.
            accounts::keep_key(&mut error, true);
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
        create_only: false,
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
    let update_frame = default_selection_update_frame(
        crate::control::command_key(caller, PATH, &format!("{}:default", args.client_request_id)),
        selection.clone(),
    );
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
pub async fn check(host: &Host, caller: &Caller, args: ProviderCheckArgs) -> SurfaceResult {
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
        .provider_registry()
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
