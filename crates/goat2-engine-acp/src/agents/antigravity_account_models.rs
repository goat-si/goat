use super::*;

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn is_select(option: &Value) -> bool {
    str_of(option, "type") == Some("select")
}

/// `option.id === "model" || option.category === "model"`.
fn model_option(options: &[Value]) -> Option<&Value> {
    options
        .iter()
        .find(|o| str_of(o, "id") == Some("model") || str_of(o, "category") == Some("model"))
}

/// v1 `antigravityThinkingConfig`: the `thought_level` select, if any.
fn thinking_config(options: &[Value]) -> Option<&Value> {
    options
        .iter()
        .find(|o| crate::probe::models::is_thought_level_option(o) && is_select(o))
}

/// What a catalog check needs to probe per-model thinking levels via `session/set_config_option`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatalogModelProbePlan {
    pub config_id: String,
    pub original_model: Option<String>,
    pub candidates: Vec<String>,
}

/// Active model slug reported by a session's `configOptions` model select, if any.
pub(crate) fn active_model_slug(options: &[Value]) -> Option<String> {
    let model = model_option(options).filter(|m| is_select(m))?;
    str_of(model, "currentValue")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// Models in `setup` that still need `session/set_config_option` probing to observe their
/// `thought_level` options: skips the already-active initial model and any model whose `_meta`
/// already advertised its thinking levels (or explicitly opted out).
pub(crate) fn catalog_model_probe_plan(setup: &SessionSetup) -> Option<CatalogModelProbePlan> {
    let model = model_option(&setup.config_options).filter(|m| is_select(m))?;
    let config_id = crate::wire::config_option_id(model)
        .map(str::trim)
        .filter(|id| !id.is_empty())?
        .to_owned();
    let original_model = str_of(model, "currentValue")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let meta_covered = meta_observed_models(&setup.config_options, setup.models.as_ref());
    let mut seen = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    for choice in flatten_select_choices(model) {
        if choice.value.trim().is_empty() || !seen.insert(choice.value.clone()) {
            continue;
        }
        if original_model.as_deref() == Some(choice.value.as_str())
            || meta_covered.contains(&choice.value)
        {
            continue;
        }
        candidates.push(choice.value);
    }
    Some(CatalogModelProbePlan {
        config_id,
        original_model,
        candidates,
    })
}

/// Build a `thought_level` select option from per-model `_meta` thinking metadata, if present.
/// Returns `None` when `_meta` does not describe thinking levels, `Some(None)` on explicit opt-out,
/// and `Some(Some(option))` when valid levels are advertised.
fn thinking_config_from_meta(
    template: Option<&Value>,
    meta: Option<&Value>,
) -> Option<Option<Value>> {
    let meta = meta.filter(|m| m.is_object())?;
    if meta.get("supportsReasoningEffort") == Some(&Value::Bool(false))
        || meta.get("supportsThoughtLevel") == Some(&Value::Bool(false))
    {
        return Some(None);
    }
    let levels = meta
        .get("reasoningEfforts")
        .or_else(|| meta.get("thoughtLevels"))
        .and_then(Value::as_array)?;
    let mut seen = std::collections::HashSet::new();
    let mut options = Vec::new();
    let mut default_entry: Option<String> = None;
    for level in levels {
        let Some(value) = level
            .get("value")
            .or_else(|| level.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        if !seen.insert(value.to_owned()) {
            continue;
        }
        let name = level
            .get("label")
            .or_else(|| level.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(value);
        let mut entry = serde_json::json!({
            "value": value,
            "name": name,
        });
        if let Some(description) = level
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            entry["description"] = Value::String(description.to_owned());
        }
        if default_entry.is_none()
            && (level.get("default") == Some(&Value::Bool(true))
                || level.get("isDefault") == Some(&Value::Bool(true)))
        {
            default_entry = Some(value.to_owned());
        }
        options.push(entry);
    }
    if options.is_empty() {
        return None;
    }
    let explicit_current = meta
        .get("reasoningEffort")
        .or_else(|| meta.get("thoughtLevel"))
        .or_else(|| meta.get("defaultThoughtLevel"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| seen.contains(*v))
        .map(str::to_owned);
    let current = explicit_current.or(default_entry).unwrap_or_default();
    let mut built = template
        .filter(|t| t.is_object())
        .cloned()
        .unwrap_or_else(|| {
            serde_json::json!({
                "id": "thought_level",
                "name": "Thinking Level",
                "category": "thought_level",
                "type": "select",
            })
        });
    if let Some(object) = built.as_object_mut() {
        object.insert("type".into(), Value::String("select".into()));
        if !object
            .get("category")
            .and_then(Value::as_str)
            .is_some_and(|c| c == "thought_level" || c == "thinking")
        {
            object.insert("category".into(), Value::String("thought_level".into()));
        }
        object.insert("options".into(), Value::Array(options));
        object.insert("currentValue".into(), Value::String(current));
    }
    Some(Some(built))
}

fn model_choice_metas(option: &Value) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for entry in option
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(value) = str_of(entry, "value").filter(|v| !v.trim().is_empty()) {
            if let Some(meta) = entry.get("_meta").filter(|m| m.is_object()) {
                out.push((value.to_owned(), meta.clone()));
            }
        } else if let Some(group) = entry.get("options").and_then(Value::as_array) {
            for choice in group {
                if let Some(value) = str_of(choice, "value").filter(|v| !v.trim().is_empty())
                    && let Some(meta) = choice.get("_meta").filter(|m| m.is_object())
                {
                    out.push((value.to_owned(), meta.clone()));
                }
            }
        }
    }
    out
}

fn meta_observed_models(
    options: &[Value],
    session_models: Option<&ModelState>,
) -> std::collections::HashSet<String> {
    let template = thinking_config(options);
    let mut covered = std::collections::HashSet::new();
    if let Some(model) = model_option(options).filter(|m| is_select(m)) {
        for (slug, meta) in model_choice_metas(model) {
            if thinking_config_from_meta(template, Some(&meta)).is_some() {
                covered.insert(slug);
            }
        }
    }
    if let Some(state) = session_models {
        for (id, _, meta) in &state.available {
            if !id.trim().is_empty() && thinking_config_from_meta(template, meta.as_ref()).is_some()
            {
                covered.insert(id.clone());
            }
        }
    }
    covered
}

pub(super) fn observe_meta_thinking_levels(
    levels: &mut ThinkingLevels,
    options: &[Value],
    session_models: Option<&ModelState>,
    authoritative: bool,
) -> std::collections::HashSet<String> {
    let template = thinking_config(options);
    let mut covered = std::collections::HashSet::new();
    let mut apply = |slug: String, meta: &Value| {
        let Some(next) = thinking_config_from_meta(template, Some(meta)) else {
            return;
        };
        covered.insert(slug.clone());
        if authoritative {
            levels.insert(slug, next);
        } else if let Some(merged) = merge_live_thinking(levels.get(&slug), next) {
            levels.insert(slug, merged);
        }
    };
    if let Some(state) = session_models {
        for (id, _, meta) in &state.available {
            if !id.trim().is_empty()
                && let Some(meta) = meta.as_ref()
            {
                apply(id.clone(), meta);
            }
        }
    }
    if let Some(model) = model_option(options).filter(|m| is_select(m)) {
        for (slug, meta) in model_choice_metas(model) {
            apply(slug, &meta);
        }
    }
    covered
}

/// v1 `sessionModelSlug`.
pub(super) fn session_model_slug(setup: &SessionSetup) -> Option<String> {
    match model_option(&setup.config_options) {
        Some(config) if is_select(config) => str_of(config, "currentValue").map(str::to_owned),
        _ => setup
            .models
            .as_ref()
            .map(|m| m.current_model_id.clone())
            .filter(|id| !id.is_empty()),
    }
}

fn select_option_values(config: &Value) -> Vec<String> {
    flatten_select_choices(config)
        .into_iter()
        .map(|c| c.value)
        .collect()
}

/// v1 `mergeLiveThinkingConfig`, extended so a previously unseen model (or one that previously
/// had no thinking option) learns its thinking levels from a live session, while a model that
/// already has an authoritative catalog default keeps that default `currentValue` if still valid.
fn merge_live_thinking(
    existing: Option<&Option<Value>>,
    next: Option<Value>,
) -> Option<Option<Value>> {
    let Some(next) = next else {
        return Some(None);
    };
    let Some(existing) = existing.and_then(Option::as_ref) else {
        return Some(Some(next));
    };
    let current = str_of(existing, "currentValue").unwrap_or_default();
    if select_option_values(&next).iter().any(|v| v == current) {
        let mut merged = next;
        merged["currentValue"] = Value::String(current.to_owned());
        Some(Some(merged))
    } else {
        Some(Some(next))
    }
}

/// v1 `observeThinkingLevels`. When the current model already advertised thinking levels in `_meta`
/// and `options` carries no top-level `thought_level` select, keep the `_meta` observation instead
/// of overwriting it with `None`.
pub(super) fn observe_thinking_levels(
    levels: &mut ThinkingLevels,
    options: &[Value],
    meta_covered: &std::collections::HashSet<String>,
    authoritative: bool,
) {
    let Some(model) = model_option(options).filter(|m| is_select(m)) else {
        return;
    };
    let Some(current) = str_of(model, "currentValue").filter(|c| !c.is_empty()) else {
        return;
    };
    let next = thinking_config(options).cloned();
    if next.is_none() && meta_covered.contains(current) {
        return;
    }
    if authoritative {
        levels.insert(current.to_owned(), next);
        return;
    }
    if let Some(merged) = merge_live_thinking(levels.get(current), next) {
        levels.insert(current.to_owned(), merged);
    }
}

/// v1 `thinkingCapabilities`: the thinking select as the model's one option, else none.
fn thinking_capabilities(config: Option<&Value>) -> ModelCapabilities {
    let descriptor = config.and_then(|c| {
        acp_provider_option_descriptors(std::slice::from_ref(c), None)
            .into_iter()
            .next()
    });
    match descriptor {
        Some(d @ ProviderOptionDescriptor::Select { .. }) => create_model_capabilities(vec![d]),
        _ => empty_capabilities(),
    }
}

/// v1 `buildAntigravityModelsFromSession`.
pub fn build_models(
    config_options: &[Value],
    session_models: Option<&ModelState>,
    thinking: &ThinkingLevels,
    default_model: Option<&str>,
    authoritative: bool,
) -> Vec<ServerProviderModel> {
    build_models_with_runtime(
        config_options,
        session_models,
        thinking,
        default_model,
        authoritative,
        None,
        PromptMedia::default(),
    )
}

/// Live context window metadata advertised in an ACP model choice or `availableModels` `_meta`,
/// ignoring zero, non-integer, or unsafe-wire-integer values (above
/// `goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER`) so serialization cannot fail and callers fall
/// back to `context_limits::model_limits`.
fn context_window_from_meta(meta: Option<&Value>) -> Option<u64> {
    let meta = meta.filter(|m| m.is_object())?;
    for key in [
        "contextWindowTokens",
        "contextWindow",
        "maxContextWindow",
        "maxInputTokens",
        "inputTokenLimit",
        "context_window_tokens",
        "context_window",
        "max_context_window",
        "max_input_tokens",
        "input_token_limit",
    ] {
        if let Some(tokens) = meta
            .get(key)
            .and_then(Value::as_u64)
            .filter(|n| (1..=goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER).contains(n))
        {
            return Some(tokens);
        }
    }
    None
}

/// Build the Antigravity model catalog with runtime-honest media capabilities from the handshake.
pub fn build_models_with_runtime(
    config_options: &[Value],
    session_models: Option<&ModelState>,
    thinking: &ThinkingLevels,
    default_model: Option<&str>,
    authoritative: bool,
    agent_version: Option<&str>,
    media: impl Into<PromptMedia>,
) -> Vec<ServerProviderModel> {
    let media = media.into();
    let config = model_option(config_options);
    let current = match config {
        Some(c) if is_select(c) => str_of(c, "currentValue").map(str::to_owned),
        _ => session_models.map(|m| m.current_model_id.clone()),
    };
    let entries: Vec<(String, String, Option<Value>)> = match config {
        Some(c) if is_select(c) => flatten_select_choices(c)
            .into_iter()
            .map(|choice| (choice.value, choice.name, choice.meta))
            .collect(),
        None => session_models
            .map(|m| {
                m.available
                    .iter()
                    .map(|(id, name, meta)| (id.clone(), name.clone(), meta.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        Some(_) => Vec::new(),
    };
    let default = match default_model {
        Some(wanted) if entries.iter().any(|(value, _, _)| value == wanted) => {
            Some(wanted.to_owned())
        }
        Some(_) => current.clone(),
        None if authoritative => current.clone(),
        None => None,
    };
    let current_thinking = thinking_config(config_options);
    let session_model_ctx = |slug: &str| {
        session_models.and_then(|state| {
            state
                .available
                .iter()
                .filter(|(id, _, _)| id == slug)
                .find_map(|(_, _, meta)| context_window_from_meta(meta.as_ref()))
        })
    };
    let mut seen = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (value, name, meta) in entries {
        if value.trim().is_empty() || !seen.insert(value.clone()) {
            continue;
        }
        let base = if name.trim().is_empty() {
            value.clone()
        } else {
            name
        };
        // The agent can list two IDs under one name; label the later ones apart.
        let shown = if names.contains(&base) {
            format!("{base} ({value})")
        } else {
            base.clone()
        };
        names.insert(base);
        let observed = if authoritative && Some(&value) == current.as_ref() {
            current_thinking.or_else(|| thinking.get(&value).and_then(Option::as_ref))
        } else {
            thinking.get(&value).and_then(Option::as_ref)
        };
        let is_default = default.as_deref() == Some(value.as_str());
        let mut capabilities = thinking_capabilities(observed);
        capabilities.audio_input = crate::agents::antigravity_prompt::audio_input_capabilities(
            media.audio,
            Some((&value, Some(&shown))),
        );
        capabilities.video_input = crate::agents::antigravity_prompt::video_input_capabilities(
            agent_version,
            media.embedded_context,
            Some((value.as_str(), Some(shown.as_str()))),
            cfg!(windows),
        );
        capabilities.context_window_tokens = context_window_from_meta(meta.as_ref())
            .or_else(|| session_model_ctx(&value))
            .or_else(|| crate::context_limits::model_limits(&value).max_tokens);
        capabilities.input_modalities = Some(goat2_contracts::ModelInputModalities {
            image: Some(true),
            audio: capabilities.audio_input.is_some().then_some(true),
            video: capabilities.video_input.is_some().then_some(true),
            pdf: None,
        });
        capabilities.supports_reasoning = capabilities
            .option_descriptors
            .as_ref()
            .is_some_and(|d| !d.is_empty())
            .then_some(true);
        out.push(ServerProviderModel {
            slug: value,
            name: shown,
            short_name: None,
            sub_provider: None,
            aliases: is_default.then(|| vec![ANTIGRAVITY_DEFAULT_MODEL.to_owned()]),
            badge: None,
            is_custom: false,
            is_default: is_default.then_some(true),
            is_legacy: None,
            supports_text_generation: None,
            capabilities: Some(capabilities),
        });
    }
    out
}
