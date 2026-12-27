//! v1 ProviderDiagnosis.ts:185-320 and ProviderOnboarding.ts:52-106.
//! Only fixed text and explicitly selected metadata cross the agent boundary.
use std::collections::BTreeSet;

use goat2_contracts::{
    ClientFrame, ProviderInstanceId, ServerProviderAuthStatus as Auth, ServerProviderEntry,
    ServerProviderState as State,
};
use serde_json::{Value, json};

use crate::api::{ErrorCode, ProviderAddableListArgs, ProviderDiagnoseArgs, SurfaceResult};
use crate::core::Host;

fn safe_result(host: &Host, mut value: Value) -> SurfaceResult {
    crate::control::redact_host_value(host, &mut value);
    SurfaceResult::ok(value)
}

fn safe_dynamic(host: &Host, value: &str) -> String {
    let mut text = value.to_owned();
    for secret in host.provider_registry().redaction_values() {
        if secret.chars().count() < crate::providers::MIN_SECRET_CHARS && text.contains(&secret) {
            text = text.replace(&secret, "[redacted]");
        }
    }
    crate::control::redact_host_text(host, &text)
}

fn diagnosis(host: &Host, entry: &ServerProviderEntry) -> Value {
    let executable_missing = || json!({"id":"executable","status":"fail","reason":"executable_missing","summary":"Provider executable is not installed.","fix":{"actor":"human","instruction":"Install the provider on this machine or set its executable path in GOAT settings.","handoff":"terminal"}});
    // A built-in GOAT switched off because its check found it missing here (#4258): the reason is the
    // install, which turns it back on, so the install check follows (v1's reason codes, no new one).
    let off_not_installed = !entry.enabled
        && !entry.probe.installed
        && entry.probe.cli == Some(goat2_contracts::ServerProviderCli::Missing);
    let mut checks = vec![if entry.enabled {
        json!({"id":"enabled","status":"pass","summary":"Provider is enabled."})
    } else if off_not_installed {
        json!({"id":"enabled","status":"fail","reason":"disabled","summary":"GOAT turned this provider off because it is not installed on this machine; it turns on once it is installed."})
    } else {
        json!({"id":"enabled","status":"fail","reason":"disabled","summary":"Provider is disabled.","fix":{"actor":"human","instruction":"Enable this provider in GOAT settings.","path":"provider.update"}})
    }];
    if off_not_installed {
        checks.push(executable_missing());
    }
    if entry.enabled {
        if entry.probe.installed {
            let status_only = entry.probe.version.is_none()
                && entry.probe.cli.is_none()
                && entry.probe.binary_path.is_none()
                && entry.probe.models.is_empty()
                && matches!(entry.probe.status, State::Error | State::Warning);
            checks.push(if status_only {
                json!({"id":"executable","status":"unknown","summary":"Provider executable availability could not be checked."})
            } else {
                json!({"id":"executable","status":"pass","summary": match &entry.probe.version { Some(v) => format!("Provider is installed (version {}).", safe_dynamic(host, v)), None => "Provider is installed.".to_owned() }})
            });
            checks.push(match entry.probe.auth.status {
                Auth::Authenticated => json!({"id":"auth","status":"pass","summary":"Provider is signed in."}),
                Auth::Unauthenticated => json!({"id":"auth","status":"fail","reason":"not_signed_in","summary":"Provider is not signed in.","fix":{"actor":"human","instruction":"Sign in to this provider on this machine.","handoff":"terminal"}}),
                Auth::Unknown => json!({"id":"auth","status":"unknown","summary":"Provider does not report its sign-in state."}),
            });
            checks.push(json!({"id":"models","status": if entry.probe.models.is_empty() {"unknown"} else {"pass"},"summary":format!("{} models reported by the provider.",entry.probe.models.len())}));
            if entry.probe.status == State::Error {
                checks.push(json!({"id":"readiness","status":"fail","reason":"probe_failed","summary":"Provider readiness check failed.","fix":{"actor":"agent","instruction":"Run provider.diagnose again; if it still fails, ask a person to check the provider.","path":"provider.diagnose"}}));
            } else if entry.probe.status == State::Warning {
                checks.push(if entry.probe.message.as_deref() == Some(crate::providers::CHECK_TIMED_OUT) {
                    json!({"id":"readiness","status":"warn","reason":"timed_out","summary":"The status check timed out."})
                } else {
                    json!({"id":"readiness","status":"warn","reason":"not_checked","summary":"Provider readiness is uncertain."})
                });
            }
        } else {
            checks.push(executable_missing());
        }
    }
    let ready = checks.iter().all(|c| c["status"] != "fail");
    let mut out = json!({"instanceId":safe_dynamic(host, entry.instance_id.as_str()),"driver":entry.driver,"configured":true,"ready":ready,"checks":checks});
    if let Some(name) = &entry.display_name {
        out["displayName"] = json!(safe_dynamic(host, name));
    }
    out
}

pub async fn diagnose(host: &Host, args: ProviderDiagnoseArgs) -> SurfaceResult {
    let arrived = tokio::time::Instant::now();
    if args
        .instance_id
        .as_deref()
        .is_some_and(|id| !crate::providers::valid_instance_id(id))
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "Invalid provider instance ID.",
            false,
        );
    }
    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };

    if let Some(remote) = target {
        let (current, actual_machine) =
            match super::remote_settings::fetch_remote_providers(host, &remote).await {
                Ok(res) => res,
                Err(res) => return res,
            };
        let entries = match args.instance_id.as_deref() {
            Some(id) if current.iter().any(|p| p.instance_id.as_str() == id) => {
                let refresh_frame = ClientFrame::RefreshProviders {
                    cwd: None,
                    req_id: "mcp-diag".to_owned(),
                    client_request_id: crate::util::new_id("mcp-diag-refresh"),
                    instance_id: Some(ProviderInstanceId::from(id)),
                    refresh_models: Some(false),
                    machine: None,
                };
                match super::remote_settings::refresh_remote_providers(
                    host,
                    &actual_machine,
                    refresh_frame,
                )
                .await
                {
                    Ok((refreshed, _)) => refreshed,
                    Err(res) => return res,
                }
            }
            _ => current,
        };
        let mut diagnoses: Vec<_> = entries
            .iter()
            .filter(|p| {
                if let Some(id) = &args.instance_id {
                    p.instance_id.as_str() == id
                } else {
                    args.driver.as_ref().is_none_or(|d| &p.driver == d)
                }
            })
            .map(|entry| diagnosis(host, entry))
            .collect();
        if diagnoses.is_empty()
            && let Some(id) = &args.instance_id
        {
            diagnoses.push(json!({
                "instanceId": safe_dynamic(host, id),
                "driver": safe_dynamic(host, args.driver.as_deref().unwrap_or("unknown")),
                "configured": false,
                "ready": false,
                "checks": [{
                    "id": "instance",
                    "status": "fail",
                    "reason": "instance_missing",
                    "summary": "No provider instance is configured with this ID.",
                    "fix": {
                        "actor": "agent",
                        "instruction": "List configured providers and use one of their instance IDs.",
                        "path": "provider.list"
                    }
                }]
            }));
        }
        return safe_result(
            host,
            json!({
                "machine": actual_machine,
                "checkedBy": "server",
                "diagnoses": diagnoses,
            }),
        );
    }

    // A headless host starts its initial probes here (providers_ready), like provider.list.
    let Some(current) = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await
    else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "providers_unavailable",
            "Provider checks are still running; call again in a minute.",
            true,
        );
    };
    let entries = match args.instance_id.as_deref() {
        // v1: a matching instanceId refreshes that instance's snapshot first.
        Some(id) if current.iter().any(|p| p.instance_id.as_str() == id) => {
            if host
                .provider_registry()
                .refresh_for_command(
                    host,
                    Some(id),
                    crate::engine::ProbeOptions::default(),
                    arrived + host.options().refresh_answer_within,
                    arrived + host.options().refresh_busy_within,
                )
                .await
                .is_err()
            {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "providers_unavailable",
                    "Provider checks could not be completed.",
                    true,
                );
            }
            host.provider_registry().current().unwrap_or(current)
        }
        _ => current,
    };
    let mut diagnoses: Vec<_> = entries
        .iter()
        .filter(|p| {
            if let Some(id) = &args.instance_id {
                p.instance_id.as_str() == id
            } else {
                args.driver.as_ref().is_none_or(|d| &p.driver == d)
            }
        })
        .map(|entry| diagnosis(host, entry))
        .collect();
    if diagnoses.is_empty()
        && let Some(id) = &args.instance_id
    {
        if let Some(instance) = host.provider_registry().instance(id) {
            diagnoses.push(json!({"instanceId":safe_dynamic(host, id),"driver":safe_dynamic(host, &instance.driver),"configured":true,"ready":false,"checks":[{"id":"driver","status":"fail","reason":"driver_unavailable","summary":"This GOAT build cannot use the configured provider driver.","fix":{"actor":"human","instruction":"Use a GOAT build that supports this provider driver."}}]}));
        } else {
            diagnoses.push(json!({"instanceId":safe_dynamic(host, id),"driver":safe_dynamic(host, args.driver.as_deref().unwrap_or("unknown")),"configured":false,"ready":false,"checks":[{"id":"instance","status":"fail","reason":"instance_missing","summary":"No provider instance is configured with this ID.","fix":{"actor":"agent","instruction":"List configured providers and use one of their instance IDs.","path":"provider.list"}}]}));
        }
    }
    safe_result(host, json!({"checkedBy":"server","diagnoses":diagnoses}))
}

fn project_addable_drivers(
    host: &Host,
    driver_names: Vec<String>,
    entries: &[ServerProviderEntry],
) -> Vec<Value> {
    driver_names
        .into_iter()
        .map(|driver| {
            // v1 built-in driver metadata (CodexDriver.ts:163, ClaudeDriver.ts:103,
            // provider-pi/profile.ts:19,31 and each driver's metadata).
            let display_name = match driver.as_str() {
                "codex" => "Codex",
                "claudeAgent" => "Claude",
                "cursor" => "Cursor",
                "antigravity" => "Antigravity",
                "acpRegistry" => "ACP Registry",
                "grok" => "Grok",
                "opencode" => "OpenCode",
                "muse" => "Muse Code",
                "pi" => "Pi",
                "omo" => "OmO",
                "mhc" => "mhc",
                "fx" => "fx",
                "aside" => "Aside",
                _ => &driver,
            };
            let own: Vec<_> = entries.iter().filter(|e| e.driver == driver).collect();
            let probe = own.iter().find(|e| e.enabled).or_else(|| own.first());
            let can_install = own
                .iter()
                .any(|e| e.setup.as_ref().is_some_and(|s| s.can_install));
            let can_auth = driver == "acpRegistry"
                || own
                    .iter()
                    .any(|e| e.setup.as_ref().is_some_and(|s| s.can_authenticate));
            let kind = match driver.as_str() {
                "codex" | "cursor" | "antigravity" => "browser",
                "claudeAgent" | "omo" | "mhc" => "terminal",
                "acpRegistry" => "agent",
                "grok" => "credentials",
                "opencode" => "command",
                _ if can_auth => "agent",
                _ => "none",
            };
            let command = if can_auth {
                None
            } else {
                match driver.as_str() {
                    "claudeAgent" => Some("claude auth login"),
                    "opencode" => Some("opencode auth login"),
                    _ => None,
                }
            };
            json!({
                "driver": driver,
                "displayName": display_name,
                "install": {
                    "state": probe.map_or("unknown", |e| if e.probe.installed { "installed" } else { "missing" }),
                    "inApp": can_install,
                    "version": probe.and_then(|e| e.probe.version.as_ref()).map(|v| safe_dynamic(host, v))
                },
                "signIn": {
                    "kind": kind,
                    "inApp": can_auth,
                    "command": command
                },
                "instances": own.iter().map(|e| json!({
                    "instanceId": safe_dynamic(host, e.instance_id.as_str()),
                    "displayName": safe_dynamic(host, e.display_name.as_deref().unwrap_or(display_name)),
                    "enabled": e.enabled,
                    "status": e.probe.status,
                    "auth": e.probe.auth.status
                })).collect::<Vec<_>>()
            })
        })
        .collect()
}

pub async fn addable_list(host: &Host, args: ProviderAddableListArgs) -> SurfaceResult {
    let target = match super::remote_settings::resolve_target(host, args.host.as_deref()) {
        Ok(target) => target,
        Err(res) => return res,
    };

    if let Some(remote) = target {
        let (entries, remote_addable_drivers, actual_machine) =
            match super::remote_settings::fetch_remote_providers_with_drivers(host, &remote).await {
                Ok(res) => res,
                Err(res) => return res,
            };
        let mut driver_set: BTreeSet<String> = remote_addable_drivers
            .unwrap_or_default()
            .into_iter()
            .collect();
        for entry in &entries {
            driver_set.insert(entry.driver.clone());
        }
        let drivers = project_addable_drivers(host, driver_set.into_iter().collect(), &entries);
        return safe_result(
            host,
            json!({
                "machine": actual_machine,
                "environmentId": safe_dynamic(host, &actual_machine.node_id),
                "drivers": drivers,
            }),
        );
    }

    let Some(entries) = host
        .providers_ready(crate::providers::FIRST_LIST_WAIT)
        .await
    else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "providers_unavailable",
            "Provider checks are still running; call again in a minute.",
            true,
        );
    };
    let environment = match host.secrets_state().memory().device_id().await {
        Ok(id) => id,
        Err(_) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "environment_unavailable",
                "Environment identity is not available.",
                true,
            );
        }
    };
    let drivers =
        project_addable_drivers(host, host.provider_registry().addable_drivers(), &entries);
    safe_result(
        host,
        json!({"environmentId":safe_dynamic(host, &environment),"drivers":drivers}),
    )
}
