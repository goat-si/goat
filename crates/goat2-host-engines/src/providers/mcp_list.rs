//! MCP `provider.list` row builder: login-aware model catalog, capability manifest, and secret-safe
//! redaction shared between `goat2-host-core` and provider tests.

use goat2_contracts::{
    ModelCapabilities, ModelSelection, ProviderOptionDescriptor, ProviderOptionSelection,
    ProviderOptionSelectionValue, ServerProviderAuthStatus, ServerProviderEntry,
    ServerProviderModel, ServerProviderState, ThreadKind,
};
use serde_json::{Map, Value, json};

use super::capability_manifest::{
    build_capability_manifest, derive_auth_source, derive_login_state,
};
use super::{MIN_SECRET_CHARS, Providers};

/// Inputs for projecting the host's provider list into the MCP `provider.list` payload.
pub struct McpProviderListInput<'a> {
    pub providers: &'a [ServerProviderEntry],
    pub local_providers: &'a Providers,
    pub remote_machine: Option<Value>,
    pub redaction_values: Vec<String>,
    pub parent_thread_id: &'a str,
    pub inherited: &'a ModelSelection,
    pub runtime_mode: &'a goat2_contracts::RuntimeMode,
    pub is_plan_mode: bool,
    pub caller_kind: ThreadKind,
    pub search: &'a str,
}

/// Redact any substring matching a stored provider secret (>= `MIN_SECRET_CHARS`) in `text`.
pub fn redact_provider_text(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_owned();
    for secret in secrets {
        if !secret.is_empty() && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[REDACTED]");
        }
    }
    out
}

/// Recursively redact stored provider secrets and pattern-matched credentials from a JSON value.
pub fn redact_provider_json(
    value: &mut Value,
    secrets: &[String],
    redact_log: &impl Fn(&str) -> String,
) {
    match value {
        Value::String(text) => {
            *text = redact_log(&redact_provider_text(text, secrets));
        }
        Value::Array(items) => {
            for item in items {
                redact_provider_json(item, secrets, redact_log);
            }
        }
        Value::Object(map) => {
            for val in map.values_mut() {
                redact_provider_json(val, secrets, redact_log);
            }
        }
        _ => {}
    }
}

/// Project `ServerProviderEntry` rows into the secret-safe MCP `provider.list` response payload.
pub fn build_mcp_provider_list(
    input: McpProviderListInput<'_>,
    redact_log: impl Fn(&str) -> String,
) -> Value {
    let (mut secrets, short): (Vec<_>, Vec<_>) = input
        .redaction_values
        .into_iter()
        .partition(|value| value.chars().count() >= MIN_SECRET_CHARS);
    secrets.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
    let redact_text = |value: &str| redact_log(&redact_provider_text(value, &secrets));
    let safe = |value: &str| !short.iter().any(|s| s == value) && redact_text(value) == value;
    let safe_opt = |value: Option<&str>| -> Option<String> {
        value
            .map(str::trim)
            .filter(|v| !v.is_empty() && !short.iter().any(|s| s == *v))
            .map(&redact_text)
    };

    let inherited = input.inherited;
    let descriptors = input
        .providers
        .iter()
        .find(|p| p.instance_id == inherited.instance_id)
        .and_then(|p| p.probe.models.iter().find(|m| m.slug == inherited.model))
        .and_then(|m| m.capabilities.as_ref())
        .and_then(|c| c.option_descriptors.as_ref());
    let inherited_options: Vec<&ProviderOptionSelection> = inherited
        .options
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|selection| {
            if !safe(&selection.id)
                || matches!(&selection.value, ProviderOptionSelectionValue::Text(value) if !safe(value))
            {
                return false;
            }
            descriptors.is_some_and(|descriptors| {
                descriptors.iter().any(|descriptor| match descriptor {
                    ProviderOptionDescriptor::Select { id, .. }
                    | ProviderOptionDescriptor::Boolean { id, .. } => id == &selection.id,
                })
            })
        })
        .collect();

    let terms: Vec<_> = input.search.split_whitespace().collect();
    let is_remote = input.remote_machine.is_some();

    let rows: Vec<Value> = input
        .providers
        .iter()
        .filter(|provider| safe(provider.instance_id.as_str()) && safe(&provider.driver))
        .map(|provider| {
            let display_name = safe_opt(provider.display_name.as_deref());
            let provider_text = format!(
                "{} {} {}",
                provider.instance_id,
                provider.driver,
                display_name.as_deref().unwrap_or("")
            )
            .to_lowercase();
            let provider_words: Vec<_> = provider_text
                .split(|c: char| !c.is_alphanumeric())
                .chain(provider_text.split_whitespace())
                .collect();
            let model_safe = |model: &ServerProviderModel| {
                safe(&model.slug) && !short.iter().any(|s| s == &model.name)
            };
            let model_text = |model: &ServerProviderModel| {
                let name = redact_text(&model.name);
                let sub = safe_opt(model.sub_provider.as_deref()).unwrap_or_default();
                format!("{} {} {}", model.slug, name, sub).to_lowercase()
            };
            let model_terms: Vec<_> =
                terms
                    .iter()
                    .copied()
                    .filter(|term| {
                        !provider_words.contains(term)
                            && (!provider_text.contains(term)
                                || provider.probe.models.iter().any(|model| {
                                    model_safe(model) && model_text(model).contains(term)
                                }))
                    })
                    .collect();

            let mut listed = Vec::new();
            let mut omitted = if model_terms.is_empty() {
                let full = matches!(
                    provider.driver.as_str(),
                    "codex" | "claudeAgent" | "muse" | "grok" | "antigravity" | "cursor"
                );
                let mut current = 0usize;
                for model in &provider.probe.models {
                    let show_current = if model.is_legacy.unwrap_or(false) {
                        false
                    } else {
                        current += 1;
                        full || current <= 24
                    };
                    if show_current
                        || model.is_custom
                        || (provider.instance_id == inherited.instance_id
                            && model.slug == inherited.model)
                    {
                        listed.push(model);
                    }
                }
                provider.probe.models.len() - listed.len()
            } else {
                let matches: Vec<_> = provider
                    .probe
                    .models
                    .iter()
                    .filter(|model| {
                        model_safe(model)
                            && model_terms
                                .iter()
                                .all(|term| model_text(model).contains(term))
                    })
                    .collect();
                let exact = |model: &&ServerProviderModel| {
                    terms.iter().any(|term| model.slug.to_lowercase() == *term)
                };
                listed.extend(matches.iter().copied().filter(exact));
                listed.extend(
                    matches
                        .iter()
                        .copied()
                        .filter(|model| !exact(model))
                        .take(16),
                );
                matches.len() - listed.len()
            };

            let before = listed.len();
            listed.retain(|model| model_safe(model));
            omitted += before - listed.len();

            let models: Vec<Value> = listed
                .iter()
                .map(|model| project_model(model, &safe, &safe_opt))
                .collect();

            let mut constraints = Vec::new();
            if !is_remote
                && input
                    .local_providers
                    .check_listed(provider.instance_id.as_str())
                    .is_err()
            {
                constraints.push("Provider instance is not available.");
            }
            if !provider.enabled {
                constraints.push("Provider instance is disabled.");
            } else {
                if !is_remote
                    && input
                        .local_providers
                        .check_model_provider_allowed(provider.instance_id.as_str())
                        .is_err()
                {
                    constraints
                        .push("Provider is not allowed by host policy (allowedModelProviders).");
                } else if !is_remote
                    && input
                        .local_providers
                        .factory_for_start(provider.instance_id.as_str())
                        .is_err()
                {
                    constraints.push("Provider driver is unavailable.");
                }
                if !provider.probe.installed {
                    constraints.push("Provider executable is not installed.");
                }
                if provider.probe.status != ServerProviderState::Ready {
                    constraints.push("Provider is not ready.");
                }
                if provider.probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
                    constraints.push("Provider is not authenticated.");
                }
            }
            if input.caller_kind == ThreadKind::Worker {
                constraints.push("A worker thread cannot start children.");
            }
            let can_run = constraints.is_empty();

            let login_state = derive_login_state(&provider.probe, &provider.driver);
            let auth_source = derive_auth_source(&provider.driver, &provider.probe.auth);
            let mut auth_obj = Map::new();
            auth_obj.insert("status".into(), json!(provider.probe.auth.status));
            auth_obj.insert("loginState".into(), json!(login_state));
            if let Some(source) = auth_source {
                auth_obj.insert("source".into(), json!(source));
            }
            if let Some(auth_type) = safe_opt(provider.probe.auth.auth_type.as_deref()) {
                auth_obj.insert("type".into(), json!(auth_type));
            }
            if let Some(label) = safe_opt(provider.probe.auth.label.as_deref()) {
                auth_obj.insert("label".into(), json!(label));
            }
            if let Some(plan_tier) = safe_opt(provider.probe.auth.plan_tier.as_deref()) {
                auth_obj.insert("planTier".into(), json!(plan_tier));
            }
            if let Some(plan_required) = provider.probe.auth.plan_required {
                auth_obj.insert("planRequired".into(), json!(plan_required));
            }
            if let Some(expired) = provider.probe.auth.expired {
                auth_obj.insert("expired".into(), json!(expired));
            }

            let mut manifest = provider.capability_manifest.clone().unwrap_or_else(|| {
                build_capability_manifest(
                    &provider.driver,
                    &provider.capabilities,
                    &provider.probe,
                    &provider.plan_mode,
                )
            });
            manifest.plan_tier = safe_opt(manifest.plan_tier.as_deref());

            let mut plan_mode = provider.plan_mode.clone();
            plan_mode.reason = safe_opt(plan_mode.reason.as_deref());

            let mut row = json!({
                "providerInstanceId": provider.instance_id,
                "driverKind": provider.driver,
                "displayName": display_name,
                "enabled": provider.enabled,
                "installed": provider.probe.installed,
                "status": provider.probe.status,
                "loginState": login_state,
                "auth": Value::Object(auth_obj),
                "models": models,
                "executionLocation": provider.capabilities.sessions.execution_location,
                "followUp": {"supported": provider.capabilities.sessions.follow_up.supported},
                "planMode": plan_mode,
                "capabilityManifest": manifest,
                "canRunChildTask": can_run,
                "canRunCrossProviderChildTask": can_run,
                "constraints": constraints,
            });
            if let Some(version) = safe_opt(provider.probe.version.as_deref()) {
                row["version"] = json!(version);
            }
            if let Some(freshness) = provider.probe.catalog_freshness {
                row["catalogFreshness"] = json!(freshness);
            }
            if let Some(fetched_at) = safe_opt(provider.probe.catalog_fetched_at.as_deref()) {
                row["catalogFetchedAt"] = json!(fetched_at);
            }
            if let Some(raw_reason) = &provider.capabilities.sessions.follow_up.reason
                && !short.iter().any(|s| s == raw_reason)
            {
                let reason = redact_log(&redact_provider_text(raw_reason, &secrets));
                let mut units = 0;
                let reason: String = reason
                    .chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= 1000
                    })
                    .collect();
                if !short.contains(&reason) {
                    row["followUp"]["reason"] = json!(reason);
                }
            }
            if omitted > 0 {
                row["omittedModels"] = json!(omitted);
            }
            row
        })
        .collect();

    let mut answer = json!({
        "parentThreadId": input.parent_thread_id,
        "inheritedProviderInstanceId": safe(inherited.instance_id.as_str()).then_some(&inherited.instance_id),
        "inheritedModel": safe(&inherited.model).then_some(&inherited.model),
        "inheritedOptions": inherited_options,
        "runtimeMode": input.runtime_mode,
        "interactionMode": if input.is_plan_mode { "plan" } else { "default" },
        "providers": rows,
        "features": {
            "appOwnedSubagents": true,
            "asyncPolling": true,
            "cancellation": false,
            "batchThreadCreation": false,
            "threadManagement": true,
            "incrementalThreadRead": false,
            "scheduledTasks": false,
            "maxBatchThreads": 0,
            "taskForceStop": false
        }
    });
    if let Some(machine) = input.remote_machine {
        answer["machine"] = machine;
    }
    redact_provider_json(&mut answer, &secrets, &redact_log);
    answer
}

fn project_model(
    model: &ServerProviderModel,
    safe: &impl Fn(&str) -> bool,
    safe_opt: &impl Fn(Option<&str>) -> Option<String>,
) -> Value {
    let mut row = json!({"id": model.slug});
    if model.name.to_lowercase() != model.slug.to_lowercase() {
        row["label"] = json!(model.name);
    }
    if let Some(short_name) = safe_opt(model.short_name.as_deref()) {
        row["shortName"] = json!(short_name);
    }
    if let Some(sub_provider) = safe_opt(model.sub_provider.as_deref()) {
        row["subProvider"] = json!(sub_provider);
    }
    if model.is_custom {
        row["custom"] = json!(true);
    }
    if model.is_default == Some(true) {
        row["isDefault"] = json!(true);
    }
    if model.is_legacy == Some(true) {
        row["isLegacy"] = json!(true);
    }
    if let Some(text_gen) = model.supports_text_generation {
        row["supportsTextGeneration"] = json!(text_gen);
    }
    if let Some(caps) = model.capabilities.as_ref() {
        if let Some(descriptors) = caps.option_descriptors.as_ref().filter(|d| !d.is_empty()) {
            let options: Vec<_> = descriptors
                .iter()
                .filter(|descriptor| match descriptor {
                    ProviderOptionDescriptor::Select { id, options, .. } => {
                        safe(id) && options.iter().all(|choice| safe(&choice.id))
                    }
                    ProviderOptionDescriptor::Boolean { id, .. } => safe(id),
                })
                .map(|descriptor| match descriptor {
                    ProviderOptionDescriptor::Select {
                        id,
                        options,
                        current_value,
                        role,
                        ..
                    } => {
                        let mut value = json!({
                            "id": id,
                            "values": options.iter().map(|choice| &choice.id).collect::<Vec<_>>()
                        });
                        if let Some(default) = current_value
                            .as_ref()
                            .filter(|v| !v.is_empty() && options.iter().any(|c| &c.id == *v))
                            .or_else(|| {
                                options
                                    .iter()
                                    .find(|c| c.is_default == Some(true))
                                    .map(|c| &c.id)
                            })
                        {
                            value["default"] = json!(default);
                        }
                        if let Some(role) = role {
                            value["role"] = json!(role);
                        }
                        value
                    }
                    ProviderOptionDescriptor::Boolean {
                        id, current_value, ..
                    } => {
                        let mut value = json!({"id": id, "values": [false, true]});
                        if let Some(default) = current_value {
                            value["default"] = json!(default);
                        }
                        value
                    }
                })
                .collect();
            row["options"] = json!(options);
        }
        if let Some(cap_obj) = project_model_capabilities(caps, safe_opt) {
            row["capabilities"] = Value::Object(cap_obj);
        }
    }
    row
}

#[test]
fn projects_native_audio_limits_without_modalities() {
    let audio = json!({"maxBytes":10,"maxTotalBytes":20,"mimeTypes":["audio/wav"]});
    let caps = serde_json::from_value(json!({"audioInput":audio})).unwrap();
    assert_eq!(
        project_model_capabilities(&caps, &|_| None).unwrap()["audioInput"],
        audio
    );
}

fn project_model_capabilities(
    caps: &ModelCapabilities,
    safe_opt: &impl Fn(Option<&str>) -> Option<String>,
) -> Option<Map<String, Value>> {
    let mut map = Map::new();
    if let Some(ctx) = caps.context_window_tokens {
        map.insert("contextWindowTokens".into(), json!(ctx));
    }
    if let Some(out) = caps.max_output_tokens {
        map.insert("maxOutputTokens".into(), json!(out));
    }
    if let Some(inputs) = caps.input_modalities.as_ref().filter(|m| !m.is_empty()) {
        map.insert("inputModalities".into(), json!(inputs));
    }
    if let Some(outputs) = caps.output_modalities.as_ref().filter(|m| !m.is_empty()) {
        map.insert("outputModalities".into(), json!(outputs));
    }
    if let Some(audio) = caps.audio_input.as_ref() {
        map.insert("audioInput".into(), json!(audio));
    }
    if let Some(video) = caps.video_input.as_ref() {
        map.insert("videoInput".into(), json!(video));
    }
    if let Some(v) = caps.supports_reasoning {
        map.insert("supportsReasoning".into(), json!(v));
    }
    if let Some(v) = caps.supports_adaptive_thinking {
        map.insert("supportsAdaptiveThinking".into(), json!(v));
    }
    if let Some(v) = caps.supports_fast_mode {
        map.insert("supportsFastMode".into(), json!(v));
    }
    if let Some(v) = caps.supports_web_search {
        map.insert("supportsWebSearch".into(), json!(v));
    }
    if let Some(v) = caps.supports_multi_agent {
        map.insert("supportsMultiAgent".into(), json!(v));
    }
    if let Some(v) = safe_opt(caps.retirement_at.as_deref()) {
        map.insert("retirementAt".into(), json!(v));
    }
    if let Some(v) = safe_opt(caps.upgrade_target_slug.as_deref()) {
        map.insert("upgradeTargetSlug".into(), json!(v));
    }
    (!map.is_empty()).then_some(map)
}
