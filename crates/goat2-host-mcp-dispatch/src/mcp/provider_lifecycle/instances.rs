//! `provider.add` and `provider.remove` handlers (local and Pen 2 remote).

use goat2_contracts::{
    ClientFrame, ProviderCodeMode, ProviderConfigPatch, ProviderInstanceId, ServerProviderEntry,
};
use goat2_host_ports::mcp::provider_lifecycle::{ProviderAddArgs, ProviderRemoveArgs};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;

use super::audit_lifecycle;

fn build_add_config(args: &ProviderAddArgs) -> ProviderConfigPatch {
    let mut config = ProviderConfigPatch::default();
    if let Some(mode) = args.code_mode {
        let val = match mode {
            ProviderCodeMode::Auto => "auto",
            ProviderCodeMode::Off => "off",
        };
        config.0.insert(
            crate::providers::settings::CODE_MODE.to_owned(),
            Some(val.to_owned()),
        );
    }
    if let Some(use_system) = args.use_system_login {
        config.0.insert(
            crate::providers::settings::USE_SYSTEM_LOGIN.to_owned(),
            Some(if use_system { "true" } else { "false" }.to_owned()),
        );
    }
    if let Some(home_path) = args
        .home_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        config.0.insert(
            crate::providers::settings::HOME_PATH.to_owned(),
            Some(home_path.to_owned()),
        );
    }
    if let Some(shadow) = args
        .shadow_home_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        config.0.insert(
            crate::providers::settings::SHADOW_HOME_PATH.to_owned(),
            Some(shadow.to_owned()),
        );
    }
    if let Some(url) = args
        .server_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        config.0.insert(
            crate::providers::settings::SERVER_URL.to_owned(),
            Some(url.to_owned()),
        );
    }
    config
}

#[allow(
    clippy::result_large_err,
    reason = "SurfaceResult is the crate-wide MCP response envelope returned by handlers"
)]
fn check_not_existing(
    entries: &[ServerProviderEntry],
    instance_id: &str,
) -> Result<(), SurfaceResult> {
    if entries
        .iter()
        .any(|e| e.instance_id.as_str().eq_ignore_ascii_case(instance_id))
    {
        return Err(SurfaceResult::err(
            ErrorCode::Conflict,
            "already_exists",
            format!(
                "Provider instance '{instance_id}' already exists. Use provider.update to modify it."
            ),
            false,
        ));
    }
    Ok(())
}

pub(super) async fn handle_add(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "provider.add";
    let decoded: ProviderAddArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                err.to_string(),
                false,
            );
        }
    };
    let config = build_add_config(&decoded);
    // An account of its own that names nothing is as safe as before.
    let is_open = |key: &String| key == crate::providers::settings::CODE_MODE;
    if (decoded.acp_agent_id.is_some() || !config.0.keys().all(is_open))
        && let Some(refused) = super::refused_by_fence()
    {
        return refused;
    }
    let target =
        match crate::control::remote_settings::resolve_target(host, decoded.host.as_deref()) {
            Ok(t) => t,
            Err(res) => return res,
        };
    let enabled = decoded.enabled.unwrap_or(true);
    let isolated_home = !decoded.instance_id.eq_ignore_ascii_case(&decoded.driver);

    if let Some(remote) = target {
        let (entries, addable, actual_machine) =
            match crate::control::remote_settings::fetch_remote_providers_with_drivers(
                host, &remote,
            )
            .await
            {
                Ok(res) => res,
                Err(res) => return res,
            };
        if let Err(res) = check_not_existing(&entries, &decoded.instance_id) {
            return res;
        }
        if let Some(drivers) = addable
            && !drivers.iter().any(|d| d == &decoded.driver)
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_driver",
                format!("Driver '{}' is not available on this host.", decoded.driver),
                false,
            );
        }
        let gate_target = crate::control::remote_settings::gate_target(&actual_machine);
        let _fenced = match crate::control::gate::fence_and_authorize_write(
            host,
            caller,
            PATH,
            Some(&gate_target),
        )
        .await
        {
            Ok(g) => g,
            Err(res) => return res,
        };
        let frame = ClientFrame::SetProviderInstance {
            req_id: "mcp".to_owned(),
            client_request_id: crate::control::command_key(
                caller,
                PATH,
                &decoded.client_request_id,
            ),
            instance_id: ProviderInstanceId::new(decoded.instance_id.clone()),
            driver: decoded.driver.clone(),
            acp_agent_id: decoded.acp_agent_id.clone(),
            enabled,
            display_name: decoded.display_name.clone(),
            config,
            environment: Vec::new(),
            machine: None,
        };
        let (_, machine) = match crate::control::remote_settings::call_remote(
            host,
            &actual_machine,
            frame,
        )
        .await
        {
            Ok(res) => res,
            Err(res) => {
                audit_lifecycle(
                    host,
                    caller,
                    PATH,
                    Some(&actual_machine),
                    &decoded.instance_id,
                    "error",
                    json!({ "driver": decoded.driver }),
                );
                return res;
            }
        };
        audit_lifecycle(
            host,
            caller,
            PATH,
            Some(&machine),
            &decoded.instance_id,
            "ok",
            json!({ "driver": decoded.driver, "isolatedHome": isolated_home }),
        );
        let mut out = json!({
            "machine": machine,
            "instanceId": decoded.instance_id,
            "driver": decoded.driver,
            "displayName": decoded.display_name,
            "enabled": enabled,
            "isolatedHome": isolated_home,
        });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
    }

    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(g) => g,
            Err(res) => return res,
        };
    let entries = host.provider_registry().current().unwrap_or_default();
    if let Err(res) = check_not_existing(&entries, &decoded.instance_id) {
        return res;
    }
    let addable = host.provider_registry().addable_drivers();
    if !addable.iter().any(|d| d == &decoded.driver) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_driver",
            format!("Driver '{}' is not available on this host.", decoded.driver),
            false,
        );
    }
    let frame = ClientFrame::SetProviderInstance {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &decoded.client_request_id),
        instance_id: ProviderInstanceId::new(decoded.instance_id.clone()),
        driver: decoded.driver.clone(),
        acp_agent_id: decoded.acp_agent_id.clone(),
        enabled,
        display_name: decoded.display_name.clone(),
        config,
        environment: Vec::new(),
        machine: None,
    };
    if let Err(error) = WsHost::command(host, frame).await {
        audit_lifecycle(
            host,
            caller,
            PATH,
            None,
            &decoded.instance_id,
            "error",
            json!({ "driver": decoded.driver }),
        );
        return crate::control::command_error_to_surface(host, error);
    }
    audit_lifecycle(
        host,
        caller,
        PATH,
        None,
        &decoded.instance_id,
        "ok",
        json!({ "driver": decoded.driver, "isolatedHome": isolated_home }),
    );
    let mut out = json!({
        "instanceId": decoded.instance_id,
        "driver": decoded.driver,
        "displayName": decoded.display_name,
        "enabled": enabled,
        "isolatedHome": isolated_home,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

pub(super) async fn handle_remove(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    const PATH: &str = "provider.remove";
    // The saved sign-in of the account goes with it.
    if let Some(refused) = super::refused_by_fence() {
        return refused;
    }
    let decoded: ProviderRemoveArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                err.to_string(),
                false,
            );
        }
    };
    let target =
        match crate::control::remote_settings::resolve_target(host, decoded.host.as_deref()) {
            Ok(t) => t,
            Err(res) => return res,
        };

    if let Some(remote) = target {
        let gate_target = format!(
            "instance:{}|{}",
            decoded.instance_id,
            crate::control::remote_settings::gate_target(&remote)
        );
        let _fenced = match crate::control::gate::fence_and_authorize_write(
            host,
            caller,
            PATH,
            Some(&gate_target),
        )
        .await
        {
            Ok(g) => g,
            Err(res) => return res,
        };
        let frame = ClientFrame::DeleteProviderInstance {
            req_id: "mcp".to_owned(),
            client_request_id: crate::control::command_key(
                caller,
                PATH,
                &decoded.client_request_id,
            ),
            instance_id: ProviderInstanceId::new(decoded.instance_id.clone()),
            machine: None,
        };
        let (_, machine) =
            match crate::control::remote_settings::call_remote(host, &remote, frame).await {
                Ok(res) => res,
                Err(res) => {
                    audit_lifecycle(
                        host,
                        caller,
                        PATH,
                        Some(&remote),
                        &decoded.instance_id,
                        "error",
                        json!({}),
                    );
                    return res;
                }
            };
        audit_lifecycle(
            host,
            caller,
            PATH,
            Some(&machine),
            &decoded.instance_id,
            "ok",
            json!({}),
        );
        let mut out = json!({
            "machine": machine,
            "instanceId": decoded.instance_id,
            "removed": true,
        });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
    }

    let _ = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await;
    let gate_target = format!("instance:{}", decoded.instance_id);
    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(&gate_target),
    )
    .await
    {
        Ok(g) => g,
        Err(res) => return res,
    };
    let frame = ClientFrame::DeleteProviderInstance {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &decoded.client_request_id),
        instance_id: ProviderInstanceId::new(decoded.instance_id.clone()),
        machine: None,
    };
    if let Err(error) = WsHost::command(host, frame).await {
        audit_lifecycle(
            host,
            caller,
            PATH,
            None,
            &decoded.instance_id,
            "error",
            json!({}),
        );
        return crate::control::command_error_to_surface(host, error);
    }
    audit_lifecycle(
        host,
        caller,
        PATH,
        None,
        &decoded.instance_id,
        "ok",
        json!({}),
    );
    SurfaceResult::ok(json!({
        "instanceId": decoded.instance_id,
        "removed": true,
    }))
}
