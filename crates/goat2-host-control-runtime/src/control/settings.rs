//! Settings allowlist, validation, CLI value parsing, and handlers for
//! `environment.settings_read` and `environment.settings_update`.

use std::collections::HashSet;

use goat2_contracts::{
    ClientFrame, ControlRiskClass, FleetRoutingRequest, HostSettings, MachineRef, RuntimeMode,
};
use goat2_host_ports::control::fleet_routing::apply_fleet_routing;
use goat2_host_ports::mcp::control_extended::find_schema_spec;
use serde_json::{Map, Value, json};

use crate::api::{
    Caller, EnvironmentSettingsReadArgs, EnvironmentSettingsUpdateArgs, ErrorCode, SurfaceResult,
    WsHost,
};
use crate::core::Host;

// The allowlist, descriptors, validators and CLI value parsing live in goat2-host-ports (PART_HOT Wave 2
// W2-ports): the CLI parses with them and the host handlers below check with them. This path keeps resolving
// them.
pub use goat2_host_ports::control::settings::*;

/// A setting without the secrets it holds, still different for another secret.
pub fn masked_setting(key: &str, value: Value) -> Value {
    match key {
        "mcpServers" => goat2_contracts::mask_mcp_servers(value),
        _ => value,
    }
}

/// A setting as it may be shown or saved.
pub fn shown_setting(host: &Host, key: &str, value: Value) -> Value {
    let mut value = masked_setting(key, value);
    crate::control::redact_host_value(host, &mut value);
    value
}

fn setting_entry_json(host: &Host, settings: &HostSettings, key: &str) -> Value {
    let value = setting_value(settings, key).unwrap_or(Value::Null);
    let value = shown_setting(host, key, value);
    let mut entry = json!({ "key": key, "access": "agent", "value": value });
    if is_person_only(key) {
        entry["access"] = json!("person");
        entry["reason"] = json!(find_schema_spec(key).and_then(|spec| spec.reason));
    }
    entry
}

pub async fn settings_of(
    host: &Host,
    machine: Option<&MachineRef>,
) -> Result<HostSettings, SurfaceResult> {
    match machine {
        None => Ok(host.settings_store().get()),
        Some(machine) => Box::pin(super::remote_settings::fetch_remote_settings(host, machine))
            .await
            .map(|(settings, _)| settings),
    }
}

/// Sends one frame to machine, None for this one, and returns its answer.
pub async fn send(
    host: &Host,
    machine: Option<&MachineRef>,
    frame: ClientFrame,
) -> Result<Value, SurfaceResult> {
    if let Some(machine) = machine {
        let sent = Box::pin(super::remote_settings::call_remote(host, machine, frame)).await;
        return sent.map(|(value, _)| value);
    }
    let answer = match frame {
        ClientFrame::FleetRouting { request, .. } => {
            Box::pin(apply_fleet_routing(host, host.settings_store(), request))
                .await
                .map(|value| json!({ "fleetRouting": value }))
        }
        frame => WsHost::command(host, frame).await.map(|value| json!(value)),
    };
    answer.map_err(|error| crate::control::command_error_to_surface(host, error))
}

/// The thread is in full access, this run has verified person provenance, and this turn was not narrowed.
pub async fn full_access_now(host: &Host, caller: &Caller) -> bool {
    let turn = format!("{}:{}", caller.thread_id, caller.run_id);
    let gate = super::exec_approval::global_control_exec_policy_gate();
    gate.effective_turn_mode(&turn, &RuntimeMode::FullAccess) == RuntimeMode::FullAccess
        && crate::grants::full_access_person_run(host, caller).await
        && gate.effective_turn_mode(&turn, &RuntimeMode::FullAccess) == RuntimeMode::FullAccess
}

/// Whether a value holds a secret, also one inside an address or a command line.
pub fn holds_secret(host: &Host, value: &Value) -> bool {
    let mut redacted = value.clone();
    crate::control::redact_host_value(host, &mut redacted);
    redacted != *value || goat2_contracts::carries_secret(value)
}

/// Provider keys and MCP secrets cross machines sealed or not at all.
pub fn secret_for_another_machine() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "remote_api_key_local_only",
        "A secret is saved only on the machine it is typed on. Nothing was sent. Leave out host, or set the secret there.",
        false,
    )
}

/// Writes any settings of machine, each the way it takes effect there. The caller holds the approval.
pub async fn apply(
    host: &Host,
    machine: Option<&MachineRef>,
    key: &str,
    patch: &Map<String, Value>,
) -> Result<(), SurfaceResult> {
    let servers = patch.get("mcpServers");
    if machine.is_some() && servers.is_some_and(|servers| holds_secret(host, servers)) {
        return Err(secret_for_another_machine());
    }
    for (sent, frame) in frames(host, machine, key, patch)
        .await?
        .into_iter()
        .enumerate()
    {
        match send(host, machine, frame).await {
            Err(SurfaceResult::Error { error }) if sent > 0 => {
                return Err(SurfaceResult::err(
                    ErrorCode::UnknownOutcome,
                    "unknown_outcome",
                    format!(
                        "Part of the change was saved, then it failed: {}",
                        error.message
                    ),
                    false,
                ));
            }
            answer => drop(answer?),
        }
    }
    Ok(())
}

async fn frames(
    host: &Host,
    machine: Option<&MachineRef>,
    key: &str,
    patch: &Map<String, Value>,
) -> Result<Vec<ClientFrame>, SurfaceResult> {
    validate_human_patch(patch).map_err(|error| SurfaceResult::from(*error))?;
    let mut rest = patch.clone();
    let mut frames = Vec::new();
    let (routing, proxy, endpoint) = (
        rest.remove("tailscaleProxyRouting"),
        rest.remove("cliProxyEnabled"),
        rest.remove("cliProxyEndpoint"),
    );
    if routing.is_some() || proxy.is_some() || endpoint.is_some() {
        frames.push(ClientFrame::FleetRouting {
            req_id: "mcp".to_owned(),
            client_request_id: format!("{key}-routing"),
            request: FleetRoutingRequest::RoutingSettings {
                tailscale_proxy_routing: routing.and_then(|on| on.as_bool()),
                cli_proxy_enabled: proxy.and_then(|on| on.as_bool()),
                // An empty address clears it.
                cli_proxy_endpoint: endpoint.map(|at| at.as_str().unwrap_or_default().to_owned()),
            },
            machine: None,
        });
    }
    let stars = rest.remove("modelFavorites");
    let current = if stars.is_some() || rest.contains_key("mcpServers") {
        settings_of(host, machine).await?
    } else {
        HostSettings::default()
    };
    if let Some(stars) = stars {
        let changes = star_changes(&json!(current.model_favorites), &stars);
        let frame = serde_json::from_value(json!({
            "type": "update_settings", "reqId": "mcp", "clientRequestId": format!("{key}-stars"),
            "setModelFavorites": changes,
        }));
        frames
            .push(frame.map_err(|_| SurfaceResult::from(*invalid_value_error("modelFavorites")))?);
    }
    if !rest.is_empty() {
        let built = build_human_update_frames("mcp", key, &rest, Some(&current.mcp_servers));
        frames.extend(built.map_err(|error| SurfaceResult::from(*error))?);
    }
    Ok(frames)
}

/// Stars change one at a time and a new one goes last, so everything after the first difference is set again.
fn star_changes(now: &Value, wanted: &Value) -> Vec<Value> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let (now, wanted) = (list(now), list(wanted));
    let same = now.iter().zip(&wanted).take_while(|(a, b)| a == b).count();
    let change = |star: &Value, on: bool| json!({ "provider": star["provider"], "model": star["model"], "favorite": on });
    let off = now[same..].iter().map(|star| change(star, false));
    off.chain(wanted[same..].iter().map(|star| change(star, true)))
        .collect()
}

/// Outside full access a person approves everything above routine, on the card of control.run.
async fn check_mode(
    host: &Host,
    caller: &Caller,
    patch: &Map<String, Value>,
) -> Result<(), Box<SurfaceResult>> {
    let above = patch.iter().filter(|(key, value)| {
        goat2_contracts::control(key)
            .is_some_and(|control| control.risk_for(value).0 > ControlRiskClass::R0Routine)
    });
    let above: Vec<&str> = above.map(|(key, _)| key.as_str()).collect();
    if above.is_empty() || full_access_now(host, caller).await {
        return Ok(());
    }
    Err(Box::new(SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "setting_not_allowed",
        format!(
            "Outside full access a person approves a change of {}. Send it with control.run, which asks them.",
            above.join(", ")
        ),
        false,
    )))
}

/// Refuses an update a person has to approve before the router opens a card for it.
#[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
pub async fn precheck_update(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(), SurfaceResult> {
    match args["patch"].as_object() {
        Some(patch) => check_mode(host, caller, patch)
            .await
            .map_err(|refused| *refused),
        None => Ok(()),
    }
}

/// `environment.settings_read` handler (read-only; no approval prompt).
pub async fn read(
    host: &Host,
    _caller: &Caller,
    args: EnvironmentSettingsReadArgs,
) -> SurfaceResult {
    let selected_keys: Vec<String> = match args.keys {
        Some(keys) => {
            if let Err(err) = validate_read_keys(&keys) {
                return (*err).into();
            }
            let mut seen = HashSet::new();
            keys.into_iter()
                .filter(|k| seen.insert(k.clone()))
                .collect()
        }
        None => known_setting_keys().map(str::to_owned).collect(),
    };

    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };

    if let Some(remote) = target {
        let (current, actual_machine) =
            match super::remote_settings::fetch_remote_settings(host, &remote).await {
                Ok(res) => res,
                Err(res) => return res,
            };
        let entries: Vec<Value> = selected_keys
            .iter()
            .map(|key| setting_entry_json(host, &current, key))
            .collect();
        return SurfaceResult::ok(json!({
            "machine": actual_machine,
            "settings": entries,
        }));
    }

    let current = host.settings_store().get();
    let entries: Vec<Value> = selected_keys
        .iter()
        .map(|key| setting_entry_json(host, &current, key))
        .collect();
    SurfaceResult::ok(json!({ "settings": entries }))
}

/// `environment.settings_update` handler (gated by `settings.write` outside `full-access`).
pub async fn update(
    host: &Host,
    caller: &Caller,
    args: EnvironmentSettingsUpdateArgs,
) -> SurfaceResult {
    const PATH: &str = "environment.settings_update";

    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };
    let client_request_id = crate::control::command_key(caller, PATH, &args.client_request_id);
    if let Err(error) = validate_patch(&args.patch) {
        return (*error).into();
    }
    if let Err(refused) = check_mode(host, caller, &args.patch).await {
        return *refused;
    }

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

    if let Err(refused) = check_mode(host, caller, &args.patch).await {
        return *refused;
    }
    if let Err(refused) = apply(host, target.as_ref(), &client_request_id, &args.patch).await {
        return refused;
    }
    let updated_keys: Vec<&str> = args.patch.keys().map(String::as_str).collect();
    let current = settings_of(host, target.as_ref()).await;
    let entries: Vec<Value> = current.map_or_else(
        |_| Vec::new(),
        |current| {
            (updated_keys.iter())
                .map(|key| setting_entry_json(host, &current, key))
                .collect()
        },
    );
    let mut out = json!({ "updated": updated_keys, "settings": entries });
    if let Some(machine) = target {
        out["machine"] = json!(machine);
    }
    SurfaceResult::ok(out)
}
