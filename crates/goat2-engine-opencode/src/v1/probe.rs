//! OpenCode 1 provider inventory probe.
use crate::{
    runtime::http::Request,
    seam::{ProbeParams, ProbeReport, UsageReport},
};
use goat2_contracts::{ModelCapabilities, ProviderProbeResult};
use goat2_engine_api::{EngineError, LaunchSpec, agent_memory_limit::MemoryLimit};
use goat2_engine_sdk::{
    catalog::ProbeCatalogUpdate,
    process::{ChildProcess, Launch},
};
use regex::Regex;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use tokio::io::AsyncReadExt;

/// Port of `apps/engine-helper/src/engines/opencode/variant.ts:3-13`.
pub(crate) fn variant_capabilities(
    provider: &str,
    variants: &[String],
) -> Option<ModelCapabilities> {
    if variants.is_empty() {
        return None;
    }
    let has = |name: &str| variants.iter().any(|v| v == name);
    let inferred = if variants.len() == 1 {
        variants.first().map(String::as_str)
    } else if provider == "anthropic" || provider.starts_with("google") {
        has("high").then_some("high")
    } else if ["openai", "opencode", "opencode-go"].contains(&provider) {
        if has("medium") {
            Some("medium")
        } else {
            has("high").then_some("high")
        }
    } else {
        None
    };
    let mut options = Vec::new();
    if inferred.is_none() {
        options.push(json!({"id":"goat:default","label":"Default"}));
    }
    for id in variants {
        let label = if id == "xhigh" {
            "Extra High".into()
        } else {
            id.split(['-', '_', '/'])
                .filter(|s| !s.is_empty())
                .map(|part| {
                    let mut chars = part.chars();
                    chars
                        .next()
                        .map(|ch| ch.to_uppercase().collect::<String>() + chars.as_str())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut option = json!({"id":id,"label":label});
        if inferred == Some(id) {
            option["isDefault"] = json!(true);
        }
        options.push(option);
    }
    serde_json::from_value(json!({"optionDescriptors":[{"id":"variant","label":"Reasoning","type":"select","options":options,"currentValue":inferred.unwrap_or("goat:default")}]})).ok()
}

fn report(
    installed: bool,
    version: Option<String>,
    status: &str,
    auth: &str,
    models: Vec<Value>,
    message: Option<&str>,
    cli: Option<&str>,
) -> ProbeReport {
    let checked_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut value = json!({"installed":installed,"version":version,"status":status,"auth":{"status":auth},"models":models,"checkedAt":checked_at});
    if let Some(message) = message {
        value["message"] = json!(message);
    }
    if let Some(cli) = cli {
        value["cli"] = json!(cli);
    }
    // The shape is fixed; should it ever not decode, the probe reports an error, never panics.
    let probe: ProviderProbeResult = serde_json::from_value(value).unwrap_or_else(|_| {
        crate::factory::error_probe(
            installed,
            None,
            goat2_contracts::ServerProviderAuthStatus::Unknown,
            "OpenCode could not be probed",
            None,
        )
    });
    ProbeReport {
        probe,
        capabilities: None,
        usage: UsageReport::Unchanged,
        catalog: ProbeCatalogUpdate::Unchanged,
    }
}

/// Port of `apps/engine-helper/src/engines/opencode/index.ts:24-150`.
pub(crate) async fn probe(params: ProbeParams) -> Result<ProbeReport, EngineError> {
    let external = params
        .external
        .as_ref()
        .is_some_and(|target| !target.url.trim().is_empty());
    let mut version = None;
    if !external {
        match cli_version(params.launch.as_ref(), params.cwd.as_ref()).await {
            Ok(found) if found.starts_with("1.") => version = Some(found),
            Ok(found) => {
                return Ok(report(
                    true,
                    Some(found),
                    "error",
                    "unknown",
                    vec![],
                    Some("OpenCode 1.x is required"),
                    None,
                ));
            }
            Err(installed) => {
                let mut output = report(
                    installed,
                    None,
                    "error",
                    "unknown",
                    vec![],
                    Some("OpenCode could not be probed"),
                    Some(if installed { "present" } else { "missing" }),
                );
                if !installed {
                    output.usage = UsageReport::Clear;
                }
                return Ok(output);
            }
        }
    }
    let cwd = params
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    // #5555: a server started on a missing or stale catalog lists OpenCode's built-in model snapshot.
    if !external {
        super::models_cache::refresh_if_stale(
            params.launch.as_ref(),
            &cwd,
            super::models_cache::REFRESH_BOUND,
        )
        .await;
    }
    let server = match super::server::open(
        cwd,
        params.launch.clone(),
        params.external.clone(),
        &[],
        MemoryLimit::None,
    )
    .await
    {
        Ok(server) => server,
        Err(error) => {
            let detail = error.to_string();
            let auth = detail.contains("rejected authentication");
            let message = if auth {
                "OpenCode server rejected authentication. Check the server URL and password."
            } else if detail.contains("The OpenCode server URL is not a valid") {
                "The OpenCode server URL is not a valid http:// or https:// URL."
            } else if detail.contains("OpenCode 1.x server version could not be verified") {
                "OpenCode 1.x server version could not be verified"
            } else if external {
                "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct."
            } else {
                "OpenCode could not be probed"
            };
            return Ok(report(
                true,
                version,
                "error",
                if auth { "unauthenticated" } else { "unknown" },
                vec![],
                Some(message),
                if external { None } else { Some("present") },
            ));
        }
    };
    let inventory = server
        .http
        .call(Request::get("/provider"))
        .await
        .and_then(|value| {
            if value.is_object() {
                Ok(value)
            } else {
                Err(crate::runtime::http::HttpError::Decode)
            }
        });
    let output = match inventory {
        Ok(inventory) => {
            let models = inventory_models(&inventory);
            let ready = !models.is_empty()
                && inventory
                    .get("connected")
                    .and_then(Value::as_array)
                    .is_some_and(|v| !v.is_empty());
            let mut result = report(
                true,
                Some(server.version.clone()),
                if ready { "ready" } else { "warning" },
                if ready { "authenticated" } else { "unknown" },
                models,
                None,
                None,
            );
            result.probe.auth.auth_type = Some("opencode".into());
            result.catalog = super::catalog::read(&server.http, params.cwd.as_deref()).await;
            if !external {
                result.usage = super::usage_limits::read(
                    &params.instance_id,
                    &result.probe.checked_at,
                    params.launch.as_ref(),
                )
                .await;
            }
            result
        }
        Err(error) => report(
            true,
            Some(server.version.clone()),
            "error",
            if external && error.is_auth() {
                "unauthenticated"
            } else {
                "unknown"
            },
            vec![],
            Some(if external && error.is_auth() {
                "OpenCode server rejected authentication. Check the server URL and password."
            } else if external {
                "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct."
            } else {
                "OpenCode could not be probed"
            }),
            if external { None } else { Some("present") },
        ),
    };
    server.server.close().await;
    Ok(output)
}

fn inventory_models(inventory: &Value) -> Vec<Value> {
    let mut models = Vec::new();
    let connected = inventory.get("connected").and_then(Value::as_array);
    for provider in inventory
        .get("all")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = provider.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !connected.is_some_and(|ids| ids.iter().any(|entry| entry.as_str() == Some(id))) {
            continue;
        }
        for model in provider
            .get("models")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|v| v.values())
        {
            let (Some(model_id), Some(name)) = (
                model.get("id").and_then(Value::as_str),
                model
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty()),
            ) else {
                continue;
            };
            let variants = model
                .get("variants")
                .and_then(Value::as_object)
                .map(|v| v.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            let default = inventory
                .get("default")
                .and_then(|v| v.get(id))
                .and_then(Value::as_str)
                == Some(model_id);
            models.push(json!({"slug":format!("{id}/{model_id}"),"name":name,"isCustom":false,"isDefault":default,"capabilities":variant_capabilities(id, &variants)}));
        }
    }
    models
}

async fn cli_version(spec: Option<&LaunchSpec>, cwd: Option<&PathBuf>) -> Result<String, bool> {
    let mut launch = Launch::new(
        spec.and_then(|s| s.binary.clone())
            .unwrap_or_else(|| "opencode".into()),
    )
    .without_host_identity();
    if let Some(spec) = spec {
        launch.args.extend(spec.args.iter().map(Into::into));
        launch
            .env_set
            .extend(spec.env.iter().map(|(k, v)| (k.into(), v.into())));
    }
    launch.args.push("--version".into());
    launch.cwd = cwd.cloned();
    let mut child = ChildProcess::spawn(&launch)
        .map_err(|error| error.kind() != std::io::ErrorKind::NotFound)?;
    let stdout = child.take_stdout().ok_or(true)?;
    let run = async {
        let mut bytes = Vec::new();
        stdout
            .take(65_537)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| true)?;
        let status = child.wait().await.map_err(|_| true)?;
        if !status.success() || bytes.len() > 65_536 {
            return Err(true);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let timed = tokio::time::timeout(Duration::from_secs(10), run).await;
    child.shutdown().await;
    let text = timed.map_err(|_| true)??;
    let regex = Regex::new(r"\b(\d+\.\d+\.\d+(?:[-+][\w.-]+)?)").map_err(|_| true)?;
    let stderr = child.stderr_tail();
    regex
        .captures(&text)
        .or_else(|| regex.captures(&stderr))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
        .ok_or(true)
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
