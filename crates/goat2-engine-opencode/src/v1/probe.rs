//! OpenCode 1 provider inventory probe.
use crate::{
    runtime::http::Request,
    seam::{ProbeParams, ProbeReport, UsageReport},
};
use goat2_contracts::{
    ModelCapabilities, ModelInputModalities, ProviderOptionChoice, ProviderOptionDescriptor,
    ProviderOptionRole, ProviderProbeResult, limits::MAX_SAFE_WIRE_INTEGER,
};
use goat2_engine_api::{EngineError, agent_memory_limit::MemoryLimit};
use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
use serde_json::{Value, json};
use std::path::PathBuf;

/// The server answers, but no model can run.
const CONNECT_PROVIDER: &str = "OpenCode has no connected provider with models. Run `opencode auth login` to connect one, then check again.";
const CONNECT_PROVIDER_EXTERNAL: &str = "The configured OpenCode server has no connected provider with models. Run `opencode auth login` on its machine to connect one, then check again.";

fn positive_safe_token_count(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(number) = value.as_u64() {
        return (number > 0 && number <= MAX_SAFE_WIRE_INTEGER).then_some(number);
    }
    let float = value.as_f64()?;
    (float.is_finite()
        && float >= 1.0
        && float <= MAX_SAFE_WIRE_INTEGER as f64
        && float.fract() == 0.0)
        .then_some(float as u64)
}

fn input_modalities(capabilities: Option<&Value>) -> Option<ModelInputModalities> {
    let input = capabilities?.get("input")?;
    let mut modalities = ModelInputModalities::default();
    if let Some(obj) = input.as_object() {
        let flag = |key: &str| obj.get(key).and_then(Value::as_bool).filter(|&v| v);
        modalities.image = flag("image");
        modalities.audio = flag("audio");
        modalities.video = flag("video");
        modalities.pdf = flag("pdf");
    } else if let Some(items) = input.as_array() {
        for item in items.iter().filter_map(Value::as_str) {
            match item.to_ascii_lowercase().as_str() {
                "image" | "images" => modalities.image = Some(true),
                "audio" => modalities.audio = Some(true),
                "video" => modalities.video = Some(true),
                "pdf" | "document" => modalities.pdf = Some(true),
                _ => {}
            }
        }
    }
    (!modalities.is_empty()).then_some(modalities)
}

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
        options.push(ProviderOptionChoice {
            id: "goat:default".into(),
            label: "Default".into(),
            description: None,
            is_default: None,
        });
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
        options.push(ProviderOptionChoice {
            id: id.clone(),
            label,
            description: None,
            is_default: (inferred == Some(id.as_str())).then_some(true),
        });
    }
    Some(ModelCapabilities {
        option_descriptors: Some(vec![ProviderOptionDescriptor::Select {
            id: "variant".into(),
            label: "Reasoning".into(),
            description: None,
            options,
            current_value: Some(inferred.unwrap_or("goat:default").into()),
            prompt_injected_values: None,
            role: Some(ProviderOptionRole::Reasoning),
        }]),
        supports_reasoning: Some(true),
        ..ModelCapabilities::default()
    })
}

fn model_capabilities(
    provider: &str,
    model: &Value,
    variants: &[String],
) -> Option<ModelCapabilities> {
    let mut caps = variant_capabilities(provider, variants).unwrap_or_default();
    let limit = model.get("limit").filter(|v| v.is_object());
    caps.context_window_tokens = positive_safe_token_count(limit.and_then(|l| l.get("context")));
    caps.max_output_tokens = positive_safe_token_count(limit.and_then(|l| l.get("output")));
    let raw_caps = model.get("capabilities").filter(|v| v.is_object());
    caps.input_modalities = input_modalities(raw_caps);
    if let Some(reasoning) = raw_caps
        .and_then(|c| c.get("reasoning"))
        .and_then(Value::as_bool)
    {
        caps.supports_reasoning = Some(reasoning);
    }
    (caps != ModelCapabilities::default()).then_some(caps)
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

pub(crate) fn version_failure(failure: crate::select::Failure) -> ProbeReport {
    let mut output = report(
        failure.installed(),
        None,
        "error",
        "unknown",
        vec![],
        Some(&failure.message("OpenCode could not be probed")),
        Some(if failure.installed() {
            "present"
        } else {
            "missing"
        }),
    );
    if !failure.installed() {
        output.usage = UsageReport::Clear;
    }
    output
}

/// Port of `apps/engine-helper/src/engines/opencode/index.ts:24-150`.
pub(crate) async fn probe(mut params: ProbeParams) -> Result<ProbeReport, EngineError> {
    let external = params
        .external
        .as_ref()
        .is_some_and(|target| !target.url.trim().is_empty());
    let mut version = None;
    if !external {
        match crate::select::local(&mut params.launch, params.cwd.as_deref()).await {
            Ok(found) if found.version.starts_with("1.") => version = Some(found.version),
            Ok(found) => {
                return Ok(report(
                    true,
                    Some(found.version),
                    "error",
                    "unknown",
                    vec![],
                    Some("OpenCode 1.x is required"),
                    None,
                ));
            }
            Err(failure) => return Ok(version_failure(failure)),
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
            params.launch.as_ref().map(|cli| &cli.spec),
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
            let local = crate::select::with_startup_cause("OpenCode could not be probed", &detail);
            let message = if auth {
                "OpenCode server rejected authentication. Check the server URL and password."
            } else if detail.contains("The OpenCode server URL is not a valid") {
                "The OpenCode server URL is not a valid http:// or https:// URL."
            } else if detail.contains("OpenCode 1.x server version could not be verified") {
                "OpenCode 1.x server version could not be verified"
            } else if external {
                "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct."
            } else {
                &local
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
                match (ready, external) {
                    (true, _) => None,
                    (false, true) => Some(CONNECT_PROVIDER_EXTERNAL),
                    (false, false) => Some(CONNECT_PROVIDER),
                },
                None,
            );
            result.probe.auth.auth_type = Some("opencode".into());
            result.probe.auth.uses_gemini_api = uses_gemini_api(&inventory);
            result.probe.auth.uses_stored_gemini_key =
                uses_stored_gemini_key(&inventory).then_some(true);
            result.catalog = super::catalog::read(&server.http, params.cwd.as_deref()).await;
            if !external {
                result.usage = super::usage_limits::read(
                    &params.instance_id,
                    &result.probe.checked_at,
                    params.launch.as_ref().map(|cli| &cli.spec),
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

/// Whether a connected provider uses a Google API, by the API package and URL of its models. A
/// connected provider that is missing from the list leaves the answer unknown.
fn uses_gemini_api(inventory: &Value) -> Option<bool> {
    let connected = inventory.get("connected")?.as_array()?;
    let all = inventory.get("all")?.as_array()?;
    let mut models = Vec::new();
    let mut complete = true;
    for id in connected {
        let listed = all
            .iter()
            .find(|provider| provider.get("id") == Some(id))
            .and_then(|provider| provider.get("models"))
            .and_then(Value::as_object)
            .filter(|models| !models.is_empty());
        match listed {
            Some(listed) => models.extend(listed.iter()),
            None => complete = false,
        }
    }
    let answer = goat2_engine_api::gemini_api::uses_gemini_api(
        models.iter().map(|(id, model)| listed_model(id, model)),
    );
    answer.filter(|uses| *uses || complete)
}

fn listed_model<'a>(
    id: &'a str,
    model: &'a Value,
) -> goat2_engine_api::gemini_api::ListedModel<'a> {
    let api = |key: &str| {
        model
            .pointer(&format!("/api/{key}"))
            .and_then(Value::as_str)
    };
    goat2_engine_api::gemini_api::ListedModel {
        model: id,
        api: api("npm"),
        url: api("url"),
    }
}

/// Whether the Google models all use the key OpenCode stores for its own Google provider or reads
/// from the environment. It names where each provider's key came from. A key from a config file, or a
/// connected provider missing from the list, leaves the key unknown.
fn uses_stored_gemini_key(inventory: &Value) -> bool {
    let list = |key: &str| inventory.get(key).and_then(Value::as_array);
    let (Some(connected), Some(all)) = (list("connected"), list("all")) else {
        return false;
    };
    let mut models = Vec::new();
    for id in connected {
        let Some(provider) = all.iter().find(|p| p.get("id") == Some(id)) else {
            return false;
        };
        let source = provider.get("source").and_then(Value::as_str);
        if id == "google"
            && (!matches!(source, Some("env" | "api"))
                || provider.pointer("/options/apiKey").is_some())
        {
            return false;
        }
        let Some(listed) = provider.get("models").and_then(Value::as_object) else {
            return false;
        };
        let id = id.as_str().unwrap_or_default();
        models.extend(listed.iter().map(|(m, model)| (id, listed_model(m, model))));
    }
    goat2_engine_api::gemini_api::uses_builtin_google_only(models)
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
            models.push(json!({"slug":format!("{id}/{model_id}"),"name":name,"isCustom":false,"isDefault":default,"capabilities":model_capabilities(id, model, &variants)}));
        }
    }
    models
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
