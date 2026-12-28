//! `provider.add` and `provider.remove` handlers (local and Pen 2 remote).

use goat2_contracts::account_settings::{MAX_TAKEN_ACCOUNT_IDS, next_account_id};
use goat2_contracts::{ClientFrame, ProviderCodeMode, ProviderConfigPatch, ProviderInstanceId};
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

/// The id the new instance gets: the asked one unless it is taken, else the next free one of its driver.
#[allow(
    clippy::result_large_err,
    reason = "SurfaceResult is the crate-wide MCP response envelope returned by handlers"
)]
fn new_instance_id<'a>(
    args: &ProviderAddArgs,
    taken: impl Iterator<Item = &'a str>,
) -> Result<String, SurfaceResult> {
    let taken: Vec<&str> = taken.collect();
    let Some(asked) = args.instance_id.as_deref() else {
        return Ok(next_account_id(&args.driver, taken));
    };
    if taken.iter().any(|id| id.eq_ignore_ascii_case(asked)) {
        return Err(already_exists(asked));
    }
    Ok(asked.to_owned())
}

fn already_exists(id: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Conflict,
        "already_exists",
        format!("Provider instance '{id}' already exists. Use provider.update to modify it."),
        false,
    )
}

/// The new instance of one `provider.add`. The id is picked from a list that can be old by the time the host writes, so
/// the frame only ever adds: a taken id is refused, and an id nobody asked for moves on to the next one.
struct Adding<'a> {
    args: &'a ProviderAddArgs,
    request_id: String,
    refused: Vec<String>,
}

impl Adding<'_> {
    fn frame(&self, id: &str, config: &ProviderConfigPatch) -> ClientFrame {
        // Another id is another request to the host. The first keeps the caller's own key.
        let client_request_id = match self.refused.len() {
            0 => self.request_id.clone(),
            tries => format!("{}:{tries}", self.request_id),
        };
        ClientFrame::SetProviderInstance {
            req_id: "mcp".to_owned(),
            client_request_id,
            instance_id: ProviderInstanceId::new(id.to_owned()),
            driver: self.args.driver.clone(),
            acp_agent_id: self.args.acp_agent_id.clone(),
            enabled: self.args.enabled.unwrap_or(true),
            display_name: self.args.display_name.clone(),
            config: config.clone(),
            environment: Vec::new(),
            create_only: true,
            machine: None,
        }
    }

    /// Whether to go on with the next id after this refusal.
    fn moves_on(&mut self, reason: &str, id: &str) -> bool {
        let next = reason == INSTANCE_EXISTS
            && self.args.instance_id.is_none()
            && self.refused.len() < MAX_TAKEN_ACCOUNT_IDS;
        if next {
            self.refused.push(id.to_owned());
        }
        next
    }
}

const INSTANCE_EXISTS: &str = "instance_exists";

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
        let first_id =
            match new_instance_id(&decoded, entries.iter().map(|e| e.instance_id.as_str())) {
                Ok(id) => id,
                Err(res) => return res,
            };
        let isolated_home = !first_id.eq_ignore_ascii_case(&decoded.driver);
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
        let mut adding = Adding {
            args: &decoded,
            request_id: crate::control::command_key(caller, PATH, &decoded.client_request_id),
            refused: Vec::new(),
        };
        let mut instance_id = first_id;
        let machine = loop {
            let frame = adding.frame(&instance_id, &config);
            let res =
                match crate::control::remote_settings::call_remote(host, &actual_machine, frame)
                    .await
                {
                    Ok((_, machine)) => break machine,
                    Err(res) => res,
                };
            let reason = match &res {
                SurfaceResult::Error { error } => error.reason.as_str(),
                _ => "",
            };
            let taken = reason == INSTANCE_EXISTS;
            if adding.moves_on(reason, &instance_id) {
                let listed = entries.iter().map(|e| e.instance_id.as_str());
                instance_id = next_account_id(
                    &decoded.driver,
                    listed.chain(adding.refused.iter().map(String::as_str)),
                );
                continue;
            }
            audit_lifecycle(
                host,
                caller,
                PATH,
                Some(&actual_machine),
                &instance_id,
                "error",
                json!({ "driver": decoded.driver }),
            );
            return if taken {
                already_exists(&instance_id)
            } else {
                res
            };
        };
        audit_lifecycle(
            host,
            caller,
            PATH,
            Some(&machine),
            &instance_id,
            "ok",
            json!({ "driver": decoded.driver, "isolatedHome": isolated_home }),
        );
        let mut out = json!({
            "machine": machine,
            "instanceId": instance_id,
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
    // Every saved instance, also one the list leaves out.
    let saved = host.provider_registry().instance_ids();
    let mut instance_id = match new_instance_id(&decoded, saved.iter().map(String::as_str)) {
        Ok(id) => id,
        Err(res) => return res,
    };
    let isolated_home = !instance_id.eq_ignore_ascii_case(&decoded.driver);
    let addable = host.provider_registry().addable_drivers();
    if !addable.iter().any(|d| d == &decoded.driver) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_driver",
            format!("Driver '{}' is not available on this host.", decoded.driver),
            false,
        );
    }
    let mut adding = Adding {
        args: &decoded,
        request_id: crate::control::command_key(caller, PATH, &decoded.client_request_id),
        refused: Vec::new(),
    };
    while let Err(error) = WsHost::command(host, adding.frame(&instance_id, &config)).await {
        if adding.moves_on(&error.reason, &instance_id) {
            let saved = host.provider_registry().instance_ids();
            let taken = saved.iter().chain(&adding.refused).map(String::as_str);
            instance_id = next_account_id(&decoded.driver, taken);
            continue;
        }
        audit_lifecycle(
            host,
            caller,
            PATH,
            None,
            &instance_id,
            "error",
            json!({ "driver": decoded.driver }),
        );
        return if error.reason == INSTANCE_EXISTS {
            already_exists(&instance_id)
        } else {
            crate::control::command_error_to_surface(host, error)
        };
    }
    audit_lifecycle(
        host,
        caller,
        PATH,
        None,
        &instance_id,
        "ok",
        json!({ "driver": decoded.driver, "isolatedHome": isolated_home }),
    );
    let mut out = json!({
        "instanceId": instance_id,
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
