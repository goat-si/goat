//! Settings allowlist, validation, CLI value parsing, and handlers for
//! `environment.settings_read` and `environment.settings_update`.

use std::collections::HashSet;

use goat2_contracts::HostSettings;
use serde_json::{Value, json};

use crate::api::{
    Caller, EnvironmentSettingsReadArgs, EnvironmentSettingsUpdateArgs, SurfaceResult, WsHost,
};
use crate::core::Host;

// The allowlist, descriptors, validators and CLI value parsing live in goat2-host-ports (PART_HOT Wave 2
// W2-ports): the CLI parses with them and the host handlers below check with them. This path keeps resolving
// them.
pub use goat2_host_ports::control::settings::*;

fn setting_entry_json(host: &Host, settings: &HostSettings, key: &str) -> Value {
    if is_person_only(key) {
        return json!({
            "key": key,
            "access": "person",
            "reason": person_only_reason(key),
        });
    }
    let mut value = agent_setting_value(settings, key).unwrap_or(Value::Null);
    crate::control::redact_host_value(host, &mut value);
    json!({
        "key": key,
        "access": "agent",
        "value": value,
    })
}

/// `environment.settings_read` handler (read-only; no approval prompt).
pub(crate) async fn read(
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
        None => ALL_KNOWN_KEYS.iter().map(|k| (*k).to_owned()).collect(),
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

    let current = host.inner.settings.get();
    let entries: Vec<Value> = selected_keys
        .iter()
        .map(|key| setting_entry_json(host, &current, key))
        .collect();
    SurfaceResult::ok(json!({ "settings": entries }))
}

/// `environment.settings_update` handler (gated by `settings.write` outside `full-access`).
pub(crate) async fn update(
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
    let frame = match build_update_frame("mcp".to_owned(), client_request_id, &args.patch) {
        Ok(frame) => frame,
        Err(err) => return (*err).into(),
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

    let updated_keys: Vec<&str> = args.patch.keys().map(String::as_str).collect();
    if let Some(remote) = target {
        let (_, actual_machine) =
            match super::remote_settings::call_remote(host, &remote, frame).await {
                Ok(res) => res,
                Err(res) => return res,
            };
        let entries: Vec<Value> =
            match super::remote_settings::fetch_remote_settings(host, &actual_machine).await {
                Ok((current, _)) => updated_keys
                    .iter()
                    .map(|key| setting_entry_json(host, &current, key))
                    .collect(),
                Err(_) => Vec::new(),
            };
        return SurfaceResult::ok(json!({
            "machine": actual_machine,
            "updated": updated_keys,
            "settings": entries,
        }));
    }

    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let current = host.inner.settings.get();
    let entries: Vec<Value> = updated_keys
        .iter()
        .map(|key| setting_entry_json(host, &current, key))
        .collect();
    SurfaceResult::ok(json!({
        "updated": updated_keys,
        "settings": entries,
    }))
}
