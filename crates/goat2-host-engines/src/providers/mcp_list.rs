//! MCP `provider.list` row builder: login-aware model catalog, capability manifest, and secret-safe
//! redaction shared between `goat2-host-core` and provider tests.

use goat2_contracts::{
    AccountClosedReason, AccountHealthStatus, HostSettings, ModelCapabilities, ModelSelection,
    ProviderAuthSource, ProviderOptionDescriptor, ProviderOptionSelection,
    ProviderOptionSelectionValue, ServerProviderAuthStatus, ServerProviderEntry,
    ServerProviderModel, ServerProviderState, ThreadKind,
};
use serde_json::{Map, Value, json};

use super::account_health::is_api_key;
use super::capability_manifest::{
    account_signed_out, build_capability_manifest, derive_auth_source, derive_login_state,
};
use super::mcp_usage::project_provider_usage;
use super::{MIN_SECRET_CHARS, Providers};

/// Inputs for projecting the host's provider list into the MCP `provider.list` payload.
pub struct McpProviderListInput<'a> {
    pub providers: &'a [ServerProviderEntry],
    pub local_providers: &'a Providers,
    pub remote_machine: Option<Value>,
    pub redaction_values: Vec<String>,
    pub parent_thread_id: Option<&'a str>,
    pub inherited: Option<&'a ModelSelection>,
    pub runtime_mode: Option<&'a goat2_contracts::RuntimeMode>,
    pub is_plan_mode: bool,
    pub caller_kind: ThreadKind,
    pub search: &'a str,
    /// The settings of the machine the providers are from, None when they could not be read.
    pub settings: Option<&'a HostSettings>,
    /// Without a search, count the models instead of naming them.
    pub counts_models_only: bool,
}

/// Text in which every email address is cut to its first character and its domain, as account labels are. A
/// person may name an account after its email, and this machine does not know the addresses of other machines.
pub fn mask_emails(text: &str) -> String {
    let ends = |c: char| {
        c.is_whitespace()
            || c.is_control()
            || matches!(
                c,
                '@' | '\u{ff20}'
                    | '<'
                    | '>'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | ','
                    | ';'
                    | ':'
                    | '"'
                    | '\''
                    | '/'
                    | '\\'
                    | '='
                    | '&'
                    | '?'
                    | '|'
                    | '`'
            )
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['@', '\u{ff20}']) {
        let sign = rest[at..].chars().next().map_or(1, char::len_utf8);
        let after = &rest[at + sign..];
        let local = rest[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| !ends(*c))
            .last();
        let domain = after[..after.find(ends).unwrap_or(after.len())].trim_end_matches(['.', '-']);
        let is_domain = domain.rsplit_once('.').is_some_and(|(name, top)| {
            !name.is_empty() && top.chars().count() > 1 && !top.chars().all(|c| c.is_ascii_digit())
        });
        match local {
            Some((start, first)) if is_domain => {
                out.push_str(&rest[..start]);
                out.push(first);
                out.push_str("\u{2022}\u{2022}\u{2022}@");
                out.push_str(domain);
                rest = &after[domain.len()..];
            }
            _ => {
                out.push_str(&rest[..at + sign]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// [mask_emails] for every text of value except the ids of models and options, which a caller passes back.
pub fn mask_emails_in(value: &mut Value) {
    match value {
        Value::String(text) if text.contains(['@', '\u{ff20}']) => *text = mask_emails(text),
        Value::Array(items) => items.iter_mut().for_each(mask_emails_in),
        Value::Object(map) => {
            for (key, value) in map {
                if !matches!(key.as_str(), "id" | "inheritedModel") {
                    mask_emails_in(value);
                }
            }
        }
        _ => {}
    }
}

/// The account side of a row: how the account is named, chosen and doing.
fn account_facts(
    provider: &ServerProviderEntry,
    providers: &[ServerProviderEntry],
    settings: Option<&HostSettings>,
) -> Map<String, Value> {
    let id = provider.instance_id.as_str();
    let driver = provider.driver.as_str();
    let slot = providers
        .iter()
        .filter(|p| p.driver == provider.driver)
        .position(|p| p.instance_id == provider.instance_id)
        .map(|n| n + 1);
    let auth = &provider.probe.auth;
    let account_type = match derive_auth_source(driver, auth) {
        _ if is_api_key(auth) => "apikey",
        Some(ProviderAuthSource::ByokApiKey) => "apikey",
        Some(ProviderAuthSource::SubscriptionOauth) => "oauth",
        _ => "other",
    };
    let is_default = settings.map(|s| {
        s.driver_default_accounts
            .get(driver)
            .map_or(driver, String::as_str)
            == id
    });
    let health = provider.account_health.as_ref().map(|h| {
        json!({
            "status": h.status,
            "closedReason": h.closed_reason,
            "cooldownUntil": h.cooldown_until,
            "cooldownBucket": h.cooldown_bucket,
            "duplicateOfInstanceId": h.duplicate_of_instance_id,
            "appealUrl": h.appeal_url,
            "diagnosticReason": h.diagnostic_reason,
        })
    });
    let usage = provider.usage.as_ref();
    let credits = usage.and_then(|u| u.credits.as_ref()).map(
        |c| json!({"hasCredits": c.has_credits, "unlimited": c.unlimited, "balance": c.balance}),
    );
    let resets = usage
        .and_then(|u| u.reset_credits.as_ref())
        .map(|r| json!({"availableCount": r.available_count, "nextExpiresAt": r.next_expires_at}));
    Map::from_iter([
        ("slotNumber".to_owned(), json!(slot)),
        ("accountType".to_owned(), json!(account_type)),
        ("isDriverDefault".to_owned(), json!(is_default)),
        ("paused".to_owned(), json!(is_paused(provider, settings))),
        ("accountHealth".to_owned(), json!(health)),
        ("credits".to_owned(), json!(credits)),
        ("resetCredits".to_owned(), json!(resets)),
    ])
}

/// None when the settings of its machine are not known and its health does not say it is paused.
fn is_paused(provider: &ServerProviderEntry, settings: Option<&HostSettings>) -> Option<bool> {
    let health = provider.account_health.as_ref();
    if health.is_some_and(|h| h.closed_reason == Some(AccountClosedReason::Paused)) {
        return Some(true);
    }
    settings.map(|s| {
        s.paused_accounts
            .get(&provider.driver)
            .is_some_and(|ids| ids.iter().any(|id| id == provider.instance_id.as_str()))
    })
}

/// Why new work that names no account skips this one now. Work that names it may still start.
fn closed_text(provider: &ServerProviderEntry) -> Option<String> {
    let health = provider.account_health.as_ref()?;
    if !matches!(
        health.status,
        AccountHealthStatus::Cooldown | AccountHealthStatus::Closed
    ) {
        return None;
    }
    let reason = health.closed_reason.as_ref()?;
    if matches!(
        reason,
        AccountClosedReason::Paused | AccountClosedReason::SignedOut
    ) {
        return None;
    }
    let until = health
        .cooldown_until
        .as_ref()
        .map(|at| format!(" until {at}"))
        .unwrap_or_default();
    Some(format!(
        "Work that names no account skips this one now ({}{until}).",
        reason.as_str()
    ))
}

/// Redact any substring matching a stored provider secret (>= `MIN_SECRET_CHARS`) in `text`
/// in a single longest-first pass (replacement markers are never re-scanned).
pub fn redact_provider_text(text: &str, secrets: &[String]) -> String {
    goat2_secret_redaction::redact_exact_needles(
        text,
        secrets,
        goat2_secret_redaction::replacement(),
    )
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
    let (secrets, short): (Vec<_>, Vec<_>) = input
        .redaction_values
        .into_iter()
        .partition(|value| value.chars().count() >= MIN_SECRET_CHARS);
    let redact_text = |value: &str| redact_log(&redact_provider_text(value, &secrets));
    let safe = |value: &str| !short.iter().any(|s| s == value) && redact_text(value) == value;
    let safe_opt = |value: Option<&str>| -> Option<String> {
        value
            .map(str::trim)
            .filter(|v| !v.is_empty() && !short.iter().any(|s| s == *v))
            .map(&redact_text)
    };

    let inherited = input.inherited;
    let descriptors = inherited.and_then(|inherited| {
        input
            .providers
            .iter()
            .find(|p| p.instance_id == inherited.instance_id)
            .and_then(|p| p.probe.models.iter().find(|m| m.slug == inherited.model))
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.option_descriptors.as_ref())
    });
    let inherited_options: Vec<&ProviderOptionSelection> = inherited
        .and_then(|inherited| inherited.options.as_deref())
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
            let display_name =
                safe_opt(provider.display_name.as_deref()).map(|name| mask_emails(&name));
            let account_name = safe_opt(provider.account_name.as_deref());
            let provider_text = format!(
                "{} {} {} {}",
                provider.instance_id,
                provider.driver,
                display_name.as_deref().unwrap_or(""),
                account_name.as_deref().unwrap_or("")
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
            let mut omitted = if input.counts_models_only && terms.is_empty() {
                provider.probe.models.len()
            } else if model_terms.is_empty() {
                let full = matches!(
                    provider.driver.as_str(),
                    "codex" | "claudeAgent" | "muse" | "grok" | "antigravity"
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
                        || inherited.is_some_and(|inherited| {
                            provider.instance_id == inherited.instance_id
                                && model.slug == inherited.model
                        })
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
                if provider.probe.status != ServerProviderState::Ready
                    && !account_signed_out(&provider.probe)
                {
                    constraints.push("Provider is not ready.");
                }
                if provider.probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
                    constraints.push("Provider is not authenticated.");
                }
            }
            if input.caller_kind == ThreadKind::Worker {
                constraints.push("A worker thread cannot start children.");
            }
            if is_paused(provider, input.settings) == Some(true) {
                constraints.push("Account is paused.");
            }
            let can_run = constraints.is_empty();
            let mut constraints: Vec<String> = constraints.into_iter().map(str::to_owned).collect();
            constraints.extend(closed_text(provider));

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
                "alias": display_name,
                "accountName": account_name,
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
            if let Some(row) = row.as_object_mut() {
                row.extend(account_facts(provider, input.providers, input.settings));
                if let Some(usage) = provider.usage.as_ref() {
                    row.insert(
                        "usage".into(),
                        project_provider_usage(usage, &secrets, &short, &safe),
                    );
                }
            }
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
        "inheritedProviderInstanceId": inherited.and_then(|inherited| safe(inherited.instance_id.as_str()).then_some(&inherited.instance_id)),
        "inheritedModel": inherited.and_then(|inherited| safe(&inherited.model).then_some(&inherited.model)),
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
    mask_emails_in(&mut answer);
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
fn emails_are_cut_to_their_first_character_and_other_text_stays() {
    for (text, masked) in [
        ("me@example.com", "m\u{2022}\u{2022}\u{2022}@example.com"),
        (
            "Work (a.b+c@mail.example.co.uk).",
            "Work (a\u{2022}\u{2022}\u{2022}@mail.example.co.uk).",
        ),
        (
            "me@example.com, you@example.org.",
            "m\u{2022}\u{2022}\u{2022}@example.com, y\u{2022}\u{2022}\u{2022}@example.org.",
        ),
        (
            "준\u{ff20}예시.한국",
            "준\u{2022}\u{2022}\u{2022}@예시.한국",
        ),
        (
            "a@me@example.com",
            "a@m\u{2022}\u{2022}\u{2022}@example.com",
        ),
        (
            "https://x.dev/?mail=me@example.com&a=1",
            "https://x.dev/?mail=m\u{2022}\u{2022}\u{2022}@example.com&a=1",
        ),
        (
            "m\u{2022}\u{2022}\u{2022}@example.com",
            "m\u{2022}\u{2022}\u{2022}@example.com",
        ),
        ("npm i @openai/codex@1.20.33", "npm i @openai/codex@1.20.33"),
        ("Work @ home", "Work @ home"),
        ("@work", "@work"),
        ("me@", "me@"),
    ] {
        assert_eq!(mask_emails(text), masked, "{text}");
    }
    let mut value =
        json!({"models": [{"id": "a@b.beta", "label": "a@b.beta"}], "inheritedModel": "a@b.beta"});
    mask_emails_in(&mut value);
    assert_eq!(value["models"][0]["id"], "a@b.beta");
    assert_eq!(value["inheritedModel"], "a@b.beta");
    assert_eq!(
        value["models"][0]["label"],
        "a\u{2022}\u{2022}\u{2022}@b.beta"
    );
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

/// A closed account says why, and stays startable for work that names it. Its credits come without the
/// provider's id of a reset, and its health without the counter clients use.
#[test]
fn a_closed_account_shows_its_reason_credits_and_still_runs_named_work() {
    let entry = json!({
        "instanceId": "codex_work", "driver": "codex", "enabled": true, "displayName": "Work",
        "accountHealth": {
            "status": "cooldown", "closedReason": "quota_exhausted", "cooldownUntil": "2026-12-24T00:00:00Z",
            "cooldownBucket": "weekly", "credentialGeneration": 7, "diagnosticReason": "The weekly limit is used up.",
        },
        "usage": {
            "providerInstanceId": "codex_work", "checkedAt": "2026-12-23T00:00:00Z", "status": "stale",
            "accountKey": "acct1_0123456789abcdef0123456789abcdef", "accountLabel": "a\u{2022}\u{2022}\u{2022}@example.com",
            "windows": [
                {"id": "gemini-5h", "kind": "session", "label": "Gemini · 5h", "usedPercent": 20.0, "resetsAt": "2026-12-23T05:00:00Z", "modelIds": ["gemini-4-neon"]},
                {"id": "weekly", "kind": "weekly", "label": "Weekly bob@example.com", "usedPercent": 100.0, "modelIds": []}
            ],
            "credits": {"hasCredits": true, "unlimited": false, "balance": "12.50"},
            "resetCredits": {"availableCount": 2, "nextExpiresAt": "2026-12-30T00:00:00Z", "nextCreditId": "opaque-1"},
        },
    });
    let mut full: Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
    ))
    .unwrap();
    full["probe"]["installed"] = json!(true);
    full["probe"]["status"] = json!("ready");
    full["probe"]["auth"] = json!({"status": "authenticated", "type": "chatgpt"});
    full.as_object_mut()
        .unwrap()
        .extend(entry.as_object().unwrap().clone());
    let mut entry: ServerProviderEntry = serde_json::from_value(full).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let local = Providers::open(dir.path(), std::collections::BTreeMap::new());
    let inherited = ModelSelection {
        instance_id: "codex".into(),
        model: "m".into(),
        options: None,
    };
    let list = |entry: &ServerProviderEntry, settings: Option<&HostSettings>| {
        build_mcp_provider_list(
            McpProviderListInput {
                providers: std::slice::from_ref(entry),
                local_providers: &local,
                remote_machine: Some(json!({"nodeId": "device-b", "name": "Mac B"})),
                redaction_values: Vec::new(),
                parent_thread_id: Some("t"),
                inherited: Some(&inherited),
                runtime_mode: Some(&goat2_contracts::RuntimeMode::FullAccess),
                is_plan_mode: false,
                caller_kind: ThreadKind::User,
                search: "",
                settings,
                counts_models_only: true,
            },
            str::to_owned,
        )["providers"][0]
            .take()
    };
    let row = list(&entry, Some(&HostSettings::default()));
    assert_eq!(row["canRunChildTask"], true, "{row}");
    assert_eq!(
        row["constraints"],
        json!([
            "Work that names no account skips this one now (quota_exhausted until 2026-12-24T00:00:00Z)."
        ])
    );
    assert_eq!(
        row["accountHealth"],
        json!({
            "status": "cooldown", "closedReason": "quota_exhausted", "cooldownUntil": "2026-12-24T00:00:00Z",
            "cooldownBucket": "weekly", "duplicateOfInstanceId": null, "appealUrl": null,
            "diagnosticReason": "The weekly limit is used up.",
        })
    );
    assert_eq!(
        row["credits"],
        json!({"hasCredits": true, "unlimited": false, "balance": "12.50"})
    );
    assert_eq!(
        row["resetCredits"],
        json!({"availableCount": 2, "nextExpiresAt": "2026-12-30T00:00:00Z"})
    );
    assert_eq!(
        row["usage"],
        json!({
            "checkedAt": "2026-12-23T00:00:00Z",
            "status": "stale",
            "windows": [
                {"id": "gemini-5h", "kind": "session", "label": "Gemini · 5h", "usedPercent": 20.0, "exhausted": false, "resetsAt": "2026-12-23T05:00:00Z", "modelIds": ["gemini-4-neon"]},
                {"id": "weekly", "kind": "weekly", "label": "Weekly b\u{2022}\u{2022}\u{2022}@example.com", "usedPercent": 100.0, "exhausted": true}
            ]
        })
    );
    assert!(row["usage"].get("accountKey").is_none() && row["usage"].get("accountLabel").is_none());
    let mut no_usage = entry.clone();
    no_usage.usage = None;
    assert!(list(&no_usage, None).get("usage").is_none());
    assert_eq!(
        (&row["isDriverDefault"], &row["paused"]),
        (&json!(false), &json!(false))
    );
    // Without the settings of its machine neither is known.
    let row = list(&entry, None);
    assert_eq!(
        (&row["isDriverDefault"], &row["paused"]),
        (&Value::Null, &Value::Null)
    );
    // An Aside that is closed takes no child task, one whose account is signed out does.
    entry.probe.status = ServerProviderState::Warning;
    entry.probe.auth.status = ServerProviderAuthStatus::Unknown;
    assert_eq!(list(&entry, None)["canRunChildTask"], false);
    entry.probe.message = Some("This Aside account is signed out.".into());
    assert_eq!(list(&entry, None)["canRunChildTask"], true);
}

#[test]
fn redact_provider_text_is_single_pass_longest_first_and_never_rescans_markers() {
    let secrets = vec![
        "secret".to_owned(),
        "secret-longer-value".to_owned(),
        "REDACTED".to_owned(),
    ];
    assert_eq!(
        redact_provider_text("prefix secret-longer-value and secret end", &secrets),
        "prefix [REDACTED] and [REDACTED] end"
    );
}
