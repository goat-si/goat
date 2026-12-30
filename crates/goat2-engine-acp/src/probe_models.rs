//! Models and option descriptors from an ACP session's live configuration, lifted from GOAT v1
//! (goat-si/goat 916b5ccc1b2):
//! - `packages/provider-acp/src/server/sessionConfig.ts:6-150` (`acpProviderOptionDescriptors`,
//!   `isAcpThoughtLevelOption`, `flattenSelectChoices`)
//! - `packages/provider-acp-registry/src/server/probe.ts:66-142,209-299` (`advertisedReasoningEffort`,
//!   `normalizeModels`, `normalizeAcpRegistryLiveConfiguration`, `acpRegistryLiveCatalogKey`,
//!   `acpRegistryAdvertisesModelCatalog`)
//! - `packages/provider-acp-registry/src/server/discoveredModels.ts` (`modelsFromDiscovery`)
//! - `packages/provider-acp-registry/src/server/liveModelConfiguration.ts`
//!   (`applyAcpRegistryLiveConfiguration`)
//! - `packages/provider-acp-registry/src/server/learnedModelOptions.ts:205-246`
//!   (`acpRegistryCurrentModelOptions`, `withAcpRegistryLearnedModelOptions`)
//! - `packages/provider-acp-registry/src/server/enrichmentCache.ts:6-37` (probe TTLs)

use std::collections::{BTreeMap, HashSet};

use goat2_contracts::{
    ModelCapabilities, ProviderModelSource, ProviderOptionChoice, ProviderOptionDescriptor,
    ProviderOptionRole, ProviderProbeResult, ServerProviderModel, ServerProviderState,
};
use serde_json::Value;

use crate::probe::support::{
    bounded_opaque_value, bounded_text, built_in_model, create_model_capabilities,
    empty_capabilities, provider_models_from_settings,
};
use crate::registry::settings::CustomModelSetting as CustomModel;
use crate::wire::{config_option_id, find_model_config_option};

/// v1 sessionConfig.ts:6.
pub const ACP_SESSION_MODE_OPTION_ID: &str = "_goat2/session-mode";
/// The id saved in model selections by earlier builds.
pub const LEGACY_ACP_SESSION_MODE_OPTION_ID: &str = "_t3/session-mode";
/// v1 sessionConfig.ts:9: a valid empty ACP choice as a non-empty GOAT id.
pub const ACP_EMPTY_OPTION_VALUE: &str = "_goat2/empty";
const MAX_OPTION_DESCRIPTORS: usize = 16;
pub(super) const MAX_OPTION_CHOICES: usize = 64;
pub(super) const MAX_TEXT_LENGTH: usize = 256;
const MAX_DESCRIPTION_LENGTH: usize = 1_024;

#[path = "probe_models_meta.rs"]
mod meta;
use meta::parse_provider_sources;
pub use meta::{advertised_reasoning_effort, advertised_speed_option};

/// v1 probe.ts:67-68, probeHelpers.ts:9.
pub const MAX_MODELS: usize = 256;
pub const MAX_NAME_LENGTH: usize = 160;
pub const MAX_ID_LENGTH: usize = 128;

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn choice_id(value: &str) -> Option<String> {
    if value.is_empty() {
        Some(ACP_EMPTY_OPTION_VALUE.to_owned())
    } else {
        bounded_opaque_value(value, MAX_TEXT_LENGTH)
    }
}

/// v1 `isAcpThoughtLevelOption` (sessionConfig.ts:25-28): Mistral Vibe 3.1 sends its level under
/// `thinking`.
pub fn is_thought_level_option(option: &Value) -> bool {
    let category = str_of(option, "category");
    category == Some("thought_level")
        || (category == Some("thinking") && str_of(option, "type") == Some("select"))
}

/// One choice of a select config option.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
    pub group: Option<String>,
    pub meta: Option<Value>,
}

fn choice_of(entry: &Value, group: Option<&str>) -> Option<SelectChoice> {
    Some(SelectChoice {
        value: str_of(entry, "value")?.to_owned(),
        name: str_of(entry, "name").unwrap_or_default().to_owned(),
        description: str_of(entry, "description").map(str::to_owned),
        group: group.map(str::to_owned),
        meta: entry.get("_meta").filter(|v| !v.is_null()).cloned(),
    })
}

/// v1 `flattenSelectChoices` (sessionConfig.ts:30-34): groups contribute their options.
pub fn flatten_select_choices(option: &Value) -> Vec<SelectChoice> {
    let mut out = Vec::new();
    for entry in option
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if entry.get("value").is_some() {
            out.extend(choice_of(entry, None));
        } else if let Some(group) = entry.get("options").and_then(Value::as_array) {
            let group_name = str_of(entry, "name").or_else(|| str_of(entry, "group"));
            out.extend(group.iter().filter_map(|item| choice_of(item, group_name)));
        }
    }
    out
}

/// v1 `selectChoices` (sessionConfig.ts:36-58).
fn select_choices(candidates: &[SelectChoice]) -> Vec<ProviderOptionChoice> {
    let mut seen = HashSet::new();
    let mut choices = Vec::new();
    for candidate in candidates {
        let Some(id) = choice_id(&candidate.value) else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let description = bounded_text(
            candidate.description.as_deref().unwrap_or_default(),
            MAX_DESCRIPTION_LENGTH,
        );
        let label = bounded_text(&candidate.name, MAX_TEXT_LENGTH);
        choices.push(ProviderOptionChoice {
            label: if label.is_empty() { id.clone() } else { label },
            id,
            description: (!description.is_empty()).then_some(description),
            is_default: None,
        });
        if choices.len() == MAX_OPTION_CHOICES {
            break;
        }
    }
    choices
}

/// v1 `AcpSessionModeState` with the mode descriptions the option descriptors show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeModes {
    pub current_mode_id: String,
    /// (id, name, description)
    pub available: Vec<(String, String, Option<String>)>,
}

/// v1 `parseSessionModeState` on a session setup response (its `modes` field).
pub fn parse_probe_modes(setup: &Value) -> Option<ProbeModes> {
    let modes = setup.get("modes").filter(|v| !v.is_null())?;
    let current = str_of(modes, "currentModeId")?.to_owned();
    let available = modes
        .get("availableModes")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|mode| {
                    let id = str_of(mode, "id")?.to_owned();
                    let name = str_of(mode, "name").unwrap_or(&id).to_owned();
                    Some((id, name, str_of(mode, "description").map(str::to_owned)))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(ProbeModes {
        current_mode_id: current,
        available,
    })
}

/// The id of a descriptor.
pub fn descriptor_id(descriptor: &ProviderOptionDescriptor) -> &str {
    match descriptor {
        ProviderOptionDescriptor::Select { id, .. }
        | ProviderOptionDescriptor::Boolean { id, .. } => id,
    }
}

fn is_reasoning_select(descriptor: &ProviderOptionDescriptor) -> bool {
    matches!(
        descriptor,
        ProviderOptionDescriptor::Select {
            role: Some(ProviderOptionRole::Reasoning),
            ..
        }
    )
}

fn safe_token_limit(tokens: u64) -> bool {
    (1..=goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER).contains(&tokens)
}

fn context_window_from_meta(meta: Option<&Value>) -> Option<u64> {
    let obj = meta.filter(|m| m.is_object())?;
    ["contextWindowTokens", "totalContextTokens"]
        .into_iter()
        .find_map(|k| obj.get(k)?.as_u64().filter(|&n| safe_token_limit(n)))
}

fn capability_hints_from_meta(
    session: Option<&Value>,
    choice: Option<&Value>,
) -> Option<ProbeModelCapabilityHints> {
    let objs = [session, choice]
        .into_iter()
        .flatten()
        .filter(|m| m.is_object());
    let bool_of = |keys: &[&str]| {
        objs.clone()
            .find_map(|m| keys.iter().find_map(|k| m.get(*k).and_then(Value::as_bool)))
    };
    let has_efforts = objs
        .clone()
        .filter_map(|m| m.get("reasoningEfforts")?.as_array())
        .flatten()
        .any(|l| {
            l.as_str()
                .or_else(|| l.get("value").or_else(|| l.get("id"))?.as_str())
                .is_some_and(|s| !s.trim().is_empty())
        });
    let supports_reasoning = bool_of(&["supportsReasoning", "supportsReasoningEffort"])
        .or_else(|| has_efforts.then_some(true));
    let supports_fast_mode = bool_of(&["supportsFastMode"]);
    (supports_reasoning.is_some() || supports_fast_mode.is_some()).then_some(
        ProbeModelCapabilityHints {
            supports_reasoning,
            supports_fast_mode,
        },
    )
}

fn is_reasoning_descriptor(d: &ProviderOptionDescriptor) -> bool {
    matches!(
        d,
        ProviderOptionDescriptor::Select { id, options, role, .. }
            if !options.is_empty()
                && (*role == Some(ProviderOptionRole::Reasoning)
                    || matches!(id.as_str(), "thought_level" | "reasoningEffort" | "reasoning_effort"))
    )
}

fn is_fast_mode_descriptor(d: &ProviderOptionDescriptor) -> bool {
    match d {
        ProviderOptionDescriptor::Boolean { id, .. } => {
            matches!(id.as_str(), "fastMode" | "fast_mode")
        }
        ProviderOptionDescriptor::Select { id, options, .. }
            if matches!(id.as_str(), "serviceTier" | "additionalSpeedTiers") =>
        {
            options.iter().any(|o| {
                let tier = o.id.trim();
                tier.eq_ignore_ascii_case("fast")
                    || tier.eq_ignore_ascii_case("ultrafast")
                    || (id == "serviceTier" && tier.eq_ignore_ascii_case("priority"))
            })
        }
        _ => false,
    }
}

fn apply_capability_flags(caps: &mut ModelCapabilities, hints: Option<&ProbeModelCapabilityHints>) {
    let r_hint = hints.and_then(|h| h.supports_reasoning);
    let f_hint = hints.and_then(|h| h.supports_fast_mode);
    if let Some(descs) = caps.option_descriptors.as_mut()
        && (r_hint == Some(false) || f_hint == Some(false))
    {
        descs.retain(|d| {
            !((r_hint == Some(false) && is_reasoning_descriptor(d))
                || (f_hint == Some(false) && is_fast_mode_descriptor(d)))
        });
    }
    let descs = caps.option_descriptors.as_deref().unwrap_or(&[]);
    caps.supports_reasoning = r_hint
        .unwrap_or_else(|| descs.iter().any(is_reasoning_descriptor))
        .then_some(true);
    caps.supports_fast_mode = f_hint
        .unwrap_or_else(|| descs.iter().any(is_fast_mode_descriptor))
        .then_some(true);
}

/// v1 `acpProviderOptionDescriptors` (sessionConfig.ts:60-150).
pub fn acp_provider_option_descriptors(
    config_options: &[Value],
    mode_state: Option<&ProbeModes>,
) -> Vec<ProviderOptionDescriptor> {
    let mut descriptors = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut mirrored_mode_choice_sets: Vec<HashSet<String>> = Vec::new();
    let mut has_mode_category = false;

    for option in config_options {
        let category = str_of(option, "category");
        // Model and collaboration_mode choices use GOAT model and interaction controls.
        if matches!(category, Some("model") | Some("collaboration_mode")) {
            continue;
        }
        let Some(id) =
            config_option_id(option).and_then(|id| bounded_opaque_value(id, MAX_TEXT_LENGTH))
        else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let description = bounded_text(
            str_of(option, "description").unwrap_or_default(),
            MAX_DESCRIPTION_LENGTH,
        );
        let description = (!description.is_empty()).then_some(description);
        let label = bounded_text(str_of(option, "name").unwrap_or_default(), MAX_TEXT_LENGTH);
        let label = if label.is_empty() { id.clone() } else { label };
        if str_of(option, "type") == Some("boolean") {
            if category == Some("mode") {
                has_mode_category = true;
            }
            descriptors.push(ProviderOptionDescriptor::Boolean {
                id,
                label,
                description,
                current_value: option.get("currentValue").and_then(Value::as_bool),
            });
            if descriptors.len() == MAX_OPTION_DESCRIPTORS {
                return descriptors;
            }
            continue;
        }
        let choices = select_choices(&flatten_select_choices(option));
        if choices.is_empty() {
            seen.remove(&id);
            continue;
        }
        if category == Some("mode") {
            has_mode_category = true;
        }
        let thought_level = is_thought_level_option(option);
        if thought_level {
            mirrored_mode_choice_sets.push(choices.iter().map(|c| c.id.clone()).collect());
        }
        let current_value = str_of(option, "currentValue")
            .and_then(choice_id)
            .filter(|current| choices.iter().any(|c| &c.id == current));
        descriptors.push(ProviderOptionDescriptor::Select {
            id,
            label,
            description,
            options: choices,
            current_value,
            prompt_injected_values: None,
            role: thought_level.then_some(ProviderOptionRole::Reasoning),
        });
        if descriptors.len() == MAX_OPTION_DESCRIPTORS {
            return descriptors;
        }
    }

    if let Some(modes) = mode_state
        && !has_mode_category
    {
        let choices = select_choices(
            &modes
                .available
                .iter()
                .map(|(id, name, description)| SelectChoice {
                    value: id.clone(),
                    name: name.clone(),
                    description: description.clone(),
                    group: None,
                    meta: None,
                })
                .collect::<Vec<_>>(),
        );
        let current_value = choice_id(&modes.current_mode_id)
            .filter(|current| choices.iter().any(|c| &c.id == current));
        // Some agents duplicate modes in config options; show each control once.
        let duplicates = mirrored_mode_choice_sets.iter().any(|ids| {
            ids.len() == choices.len() && choices.iter().all(|choice| ids.contains(&choice.id))
        });
        if choices.len() > 1 && !duplicates && !seen.contains(ACP_SESSION_MODE_OPTION_ID) {
            descriptors.push(ProviderOptionDescriptor::Select {
                id: ACP_SESSION_MODE_OPTION_ID.to_owned(),
                label: "Mode".to_owned(),
                description: Some("Session mode advertised by the ACP agent.".to_owned()),
                options: choices,
                current_value,
                prompt_injected_values: None,
                role: None,
            });
        }
    }
    descriptors.truncate(MAX_OPTION_DESCRIPTORS);
    descriptors
}

/// v1 `AcpRegistryProbeModel`: one advertised model. `reasoning_effort` is v1's
/// `reasoningEffort`: None when unset, `Some(None)` for an explicit opt-out.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeModel {
    pub id: String,
    pub name: String,
    pub short_name: Option<String>,
    pub sub_provider: Option<String>,
    pub context_window_tokens: Option<u64>,
    pub description: Option<String>,
    pub reasoning_effort: Option<Option<ProviderOptionDescriptor>>,
    pub speeds: Option<ProviderOptionDescriptor>,
}

fn normalized_model(id: String, candidate: &ProbeModel) -> ProbeModel {
    let trim = |v: Option<&String>, max| v.map(|s| bounded_text(s, max)).filter(|s| !s.is_empty());
    let name = bounded_text(&candidate.name, MAX_NAME_LENGTH);
    ProbeModel {
        name: if name.is_empty() { id.clone() } else { name },
        short_name: trim(candidate.short_name.as_ref(), MAX_NAME_LENGTH),
        sub_provider: trim(candidate.sub_provider.as_ref(), MAX_NAME_LENGTH),
        context_window_tokens: candidate
            .context_window_tokens
            .filter(|&n| safe_token_limit(n)),
        id,
        description: trim(candidate.description.as_ref(), MAX_DESCRIPTION_LENGTH),
        reasoning_effort: None,
        speeds: None,
    }
}

/// v1 `normalizeModels` (probe.ts:121-142).
pub fn normalize_models(
    candidates: &[ProbeModel],
    current_model_id: Option<&str>,
) -> Vec<ProbeModel> {
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for candidate in candidates {
        if models.len() == MAX_MODELS {
            break;
        }
        let Some(id) = bounded_opaque_value(&candidate.id, MAX_ID_LENGTH) else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        models.push(normalized_model(id, candidate));
    }
    // Keep the running model visible even when its advertised position exceeds the cap.
    if let Some(current) = current_model_id
        && models.len() == MAX_MODELS
        && !seen.contains(current)
        && let Some(candidate) = candidates.iter().find(|c| c.id == current)
    {
        models[MAX_MODELS - 1] = normalized_model(current.to_owned(), candidate);
    }
    models
}

/// What a model's `_meta` says about itself: `Some(false)` is an explicit opt-out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProbeModelCapabilityHints {
    pub supports_reasoning: Option<bool>,
    pub supports_fast_mode: Option<bool>,
}

/// v1 `AcpRegistryLiveConfiguration` (probe.ts:209-219).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveConfiguration {
    pub prompt_audio: bool,
    pub models: Vec<ProbeModel>,
    pub provider_sources: Vec<ProviderModelSource>,
    pub current_model_id: Option<String>,
    pub config_options: Vec<ProviderOptionDescriptor>,
    pub model_option_ids: Vec<String>,
    pub model_capability_hints: BTreeMap<String, ProbeModelCapabilityHints>,
    /// The environment of the session that reported it, when a session did.
    pub environment_key: Option<String>,
    /// A single model from an explicit select is the agent's deliberate catalog.
    pub models_from_model_select: bool,
}

/// v1 `acpRegistryLiveCatalogKey` (probe.ts:221-228).
pub fn live_catalog_key(configuration: &LiveConfiguration) -> String {
    if configuration.models.is_empty() {
        return String::new();
    }
    let models: Vec<String> = configuration
        .models
        .iter()
        .map(|m| format!("{}\0{}", m.id, m.name))
        .collect();
    format!(
        "{}:{}",
        if configuration.models_from_model_select {
            "select"
        } else {
            "list"
        },
        models.join("\u{1f}")
    )
}

fn session_models(model_state: Option<&Value>) -> Vec<&Value> {
    model_state
        .and_then(|state| state.get("availableModels"))
        .and_then(Value::as_array)
        .map(|list| list.iter().collect())
        .unwrap_or_default()
}

/// v1 `normalizeAcpRegistryLiveConfiguration` (probe.ts:230-283). `model_state` is the setup
/// response's `models` object (unstable ACP session models).
pub fn normalize_live_configuration(
    config_options: &[Value],
    mode_state: Option<&ProbeModes>,
    model_state: Option<&Value>,
    include_catalog: bool,
) -> LiveConfiguration {
    let model_state = model_state.filter(|v| !v.is_null());
    let model_option = find_model_config_option(config_options);
    let current = match model_option {
        Some(option) if str_of(option, "type") == Some("select") => {
            str_of(option, "currentValue").map(str::to_owned)
        }
        _ => model_state
            .and_then(|state| str_of(state, "currentModelId"))
            .map(str::to_owned),
    };
    let provider_sources = parse_provider_sources(model_option);
    let mut choice_metas: BTreeMap<String, Value> = BTreeMap::new();
    let meta_fields = |meta: Option<&Value>, group: Option<String>| {
        (
            meta.and_then(|m| str_of(m, "shortName")).map(str::to_owned),
            meta.and_then(|m| str_of(m, "subProvider").or_else(|| str_of(m, "sourceId")))
                .map(str::to_owned)
                .or(group),
            context_window_from_meta(meta),
        )
    };
    let candidates: Vec<ProbeModel> = match model_option {
        None => session_models(model_state)
            .into_iter()
            .filter_map(|model| {
                let (short_name, sub_provider, context_window_tokens) =
                    meta_fields(model.get("_meta").filter(|v| !v.is_null()), None);
                Some(ProbeModel {
                    id: str_of(model, "modelId")?.to_owned(),
                    name: str_of(model, "name").unwrap_or_default().to_owned(),
                    short_name,
                    sub_provider,
                    context_window_tokens,
                    description: str_of(model, "description").map(str::to_owned),
                    reasoning_effort: None,
                    speeds: None,
                })
            })
            .collect(),
        Some(option) => flatten_select_choices(option)
            .into_iter()
            .map(|choice| {
                let (short_name, sub_provider, context_window_tokens) =
                    meta_fields(choice.meta.as_ref(), choice.group);
                if let Some(meta) = choice.meta {
                    choice_metas.insert(choice.value.clone(), meta);
                }
                ProbeModel {
                    id: choice.value,
                    name: choice.name,
                    short_name,
                    sub_provider,
                    context_window_tokens,
                    description: choice.description,
                    reasoning_effort: None,
                    speeds: None,
                }
            })
            .collect(),
    };
    let bounded_current = current.and_then(|c| bounded_opaque_value(&c, MAX_ID_LENGTH));
    let effort_option = config_options
        .iter()
        .find(|o| str_of(o, "category") == Some("thought_level"))
        .or_else(|| config_options.iter().find(|o| is_thought_level_option(o)));
    let speed_option = config_options
        .iter()
        .find(|o| config_option_id(o) == Some("serviceTier"));
    let available = session_models(model_state);
    let mut model_capability_hints = BTreeMap::new();
    let models: Vec<ProbeModel> = normalize_models(&candidates, bounded_current.as_deref())
        .into_iter()
        .map(|mut model| {
            let session_meta = available
                .iter()
                .find(|info| str_of(info, "modelId") == Some(model.id.as_str()))
                .and_then(|info| info.get("_meta"));
            let choice_meta = choice_metas.get(&model.id);
            let meta = session_meta.or(choice_meta);
            model.context_window_tokens = model
                .context_window_tokens
                .or_else(|| context_window_from_meta(session_meta))
                .or_else(|| context_window_from_meta(choice_meta));
            model.reasoning_effort = advertised_reasoning_effort(effort_option, meta);
            model.speeds = advertised_speed_option(speed_option, meta);
            if let Some(hints) = capability_hints_from_meta(session_meta, choice_meta) {
                model_capability_hints.insert(model.id.clone(), hints);
            }
            model
        })
        .collect();
    let descriptors = acp_provider_option_descriptors(config_options, mode_state);
    let model_option_ids: HashSet<&str> = config_options
        .iter()
        .filter(|o| is_thought_level_option(o) || str_of(o, "category") == Some("model_config"))
        .filter_map(config_option_id)
        .collect();
    let current_model_id = bounded_current.filter(|c| models.iter().any(|m| &m.id == c));
    let (models, provider_sources, model_capability_hints) = if include_catalog {
        (models, provider_sources, model_capability_hints)
    } else {
        Default::default()
    };
    LiveConfiguration {
        prompt_audio: false,
        models,
        provider_sources,
        current_model_id,
        model_option_ids: descriptors
            .iter()
            .map(descriptor_id)
            .filter(|id| model_option_ids.contains(id))
            .map(str::to_owned)
            .collect(),
        model_capability_hints,
        config_options: descriptors,
        environment_key: None,
        models_from_model_select: include_catalog && model_option.is_some(),
    }
}

/// v1 `acpRegistryAdvertisesModelCatalog` (probe.ts:290-299).
pub fn advertises_model_catalog(config_options: &[Value], model_state: Option<&Value>) -> bool {
    find_model_config_option(config_options)
        .is_some_and(|option| flatten_select_choices(option).len() > 1)
        || session_models(model_state.filter(|v| !v.is_null())).len() > 1
}

/// v1 `modelsFromDiscovery` (discoveredModels.ts:9-75).
pub fn models_from_discovery(
    discovery: Option<&LiveConfiguration>,
    custom_models: &[CustomModel],
    previous_models: &[ServerProviderModel],
) -> Vec<ServerProviderModel> {
    let mut capabilities = match discovery {
        Some(d) if !d.config_options.is_empty() => {
            create_model_capabilities(d.config_options.clone())
        }
        _ => empty_capabilities(),
    };
    apply_capability_flags(&mut capabilities, None);
    let model_option_ids: HashSet<&str> = discovery
        .map(|d| d.model_option_ids.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let shared: Vec<ProviderOptionDescriptor> = discovery
        .map(|d| {
            d.config_options
                .iter()
                .filter(|desc| !model_option_ids.contains(descriptor_id(desc)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let shared_ids: HashSet<&str> = shared.iter().map(descriptor_id).collect();
    let current = discovery.and_then(|d| d.current_model_id.as_deref());
    let capabilities_for = |model: &ProbeModel| -> ModelCapabilities {
        let is_current = Some(model.id.as_str()) == current;
        let mut caps = if is_current && model.reasoning_effort.is_none() && model.speeds.is_none() {
            capabilities.clone()
        } else {
            let inherited: Vec<ProviderOptionDescriptor> = if is_current {
                capabilities.option_descriptors.clone().unwrap_or_default()
            } else {
                let previous = previous_models
                    .iter()
                    .find(|m| m.slug == model.id)
                    .and_then(|m| m.capabilities.as_ref())
                    .and_then(|c| c.option_descriptors.clone())
                    .unwrap_or_default();
                shared
                    .iter()
                    .cloned()
                    .chain(
                        previous
                            .into_iter()
                            .filter(|d| !shared_ids.contains(descriptor_id(d))),
                    )
                    .collect()
            };
            let after_effort: Vec<ProviderOptionDescriptor> = match &model.reasoning_effort {
                None => inherited,
                Some(effort) => {
                    let effort_id = effort.as_ref().map(descriptor_id);
                    inherited
                        .into_iter()
                        .filter(|d| Some(descriptor_id(d)) != effort_id && !is_reasoning_select(d))
                        .chain(effort.clone())
                        .collect()
                }
            };
            let descriptors: Vec<ProviderOptionDescriptor> = match &model.speeds {
                None => after_effort,
                Some(speed) => {
                    let speed_id = descriptor_id(speed);
                    after_effort
                        .into_iter()
                        .filter(|d| descriptor_id(d) != speed_id)
                        .chain(std::iter::once(speed.clone()))
                        .collect()
                }
            };
            if descriptors.is_empty() {
                empty_capabilities()
            } else {
                create_model_capabilities(descriptors)
            }
        };
        if let Some(tokens) = model.context_window_tokens.filter(|&n| safe_token_limit(n)) {
            caps.context_window_tokens = Some(tokens);
        }
        apply_capability_flags(
            &mut caps,
            discovery.and_then(|d| d.model_capability_hints.get(&model.id)),
        );
        caps
    };
    let discovered = discovery.map(|d| d.models.as_slice()).unwrap_or_default();
    let built_in: Vec<ServerProviderModel> = if discovered.is_empty() {
        let mut model = built_in_model("default", "Default");
        model.is_default = Some(true);
        model.capabilities = Some(capabilities.clone());
        vec![model]
    } else {
        discovered
            .iter()
            .map(|probe_model| {
                let mut model = built_in_model(probe_model.id.clone(), probe_model.name.clone());
                model.short_name = probe_model.short_name.clone();
                model.sub_provider = probe_model.sub_provider.clone();
                if Some(probe_model.id.as_str()) == current {
                    model.is_default = Some(true);
                }
                model.capabilities = Some(capabilities_for(probe_model));
                model
            })
            .collect()
    };
    provider_models_from_settings(built_in, custom_models, Some(capabilities))
}

/// v1 `applyAcpRegistryLiveConfiguration` (liveModelConfiguration.ts:6-52): what a live session
/// reported replaces the probed models; a lone non-select model does not replace a probed list.
pub fn apply_live_configuration(
    provider: &ProviderProbeResult,
    configuration: &LiveConfiguration,
    custom_models: &[CustomModel],
    previous_models: Option<&[ServerProviderModel]>,
) -> ProviderProbeResult {
    let previous_models = previous_models.unwrap_or(&provider.models);
    let probed: Vec<&ServerProviderModel> =
        provider.models.iter().filter(|m| !m.is_custom).collect();
    let provisional = configuration.models.len() == 1
        && !configuration.models_from_model_select
        && probed.len() > 1;
    let use_live =
        configuration.models.len() > 1 || (configuration.models.len() == 1 && !provisional);
    let selected = match &configuration.current_model_id {
        Some(current) if probed.iter().any(|m| &m.slug == current) => Some(current.clone()),
        _ => probed
            .iter()
            .find(|m| m.is_default == Some(true))
            .map(|m| m.slug.clone()),
    };
    let discovery = if use_live {
        configuration.clone()
    } else {
        let preserved_hints: BTreeMap<String, ProbeModelCapabilityHints> = probed
            .iter()
            .filter_map(|m| {
                let c = m.capabilities.as_ref()?;
                let r = (c.supports_reasoning == Some(true)).then_some(true);
                let f = (c.supports_fast_mode == Some(true)).then_some(true);
                (r.is_some() || f.is_some()).then(|| {
                    (
                        m.slug.clone(),
                        ProbeModelCapabilityHints {
                            supports_reasoning: r,
                            supports_fast_mode: f,
                        },
                    )
                })
            })
            .collect();
        LiveConfiguration {
            models: probed
                .iter()
                .map(|m| ProbeModel {
                    id: m.slug.clone(),
                    name: m.name.clone(),
                    short_name: m.short_name.clone(),
                    sub_provider: m.sub_provider.clone(),
                    context_window_tokens: m
                        .capabilities
                        .as_ref()
                        .and_then(|c| c.context_window_tokens),
                    description: None,
                    reasoning_effort: None,
                    speeds: None,
                })
                .collect(),
            model_capability_hints: preserved_hints,
            current_model_id: selected.clone(),
            ..configuration.clone()
        }
    };
    let mut next = provider.clone();
    next.message = None;
    if provider.status != ServerProviderState::Disabled {
        next.status = ServerProviderState::Ready;
    }
    next.models = if !use_live && configuration.config_options.is_empty() {
        with_default_model(&provider.models, selected.as_deref())
    } else {
        let previous: Vec<ServerProviderModel> = previous_models
            .iter()
            .filter(|m| !m.is_custom)
            .cloned()
            .collect();
        models_from_discovery(Some(&discovery), custom_models, &previous)
    };
    apply_generic_acp_audio_capabilities(&mut next.models, configuration.prompt_audio);
    if !configuration.provider_sources.is_empty() {
        next.provider_sources = Some(configuration.provider_sources.clone());
    }
    next
}

/// v1 `withAcpRegistryDefaultModel` (liveModelConfiguration.ts:54-69).
fn with_default_model(
    models: &[ServerProviderModel],
    current: Option<&str>,
) -> Vec<ServerProviderModel> {
    let Some(current) = current else {
        return models.to_vec();
    };
    models
        .iter()
        .map(|model| {
            if model.is_custom {
                return model.clone();
            }
            let is_default = model.slug == current;
            if model.is_default.unwrap_or(false) == is_default {
                return model.clone();
            }
            let mut next = model.clone();
            next.is_default = is_default.then_some(true);
            next
        })
        .collect()
}

/// v1 `acpRegistryCurrentModelOptions` (learnedModelOptions.ts:205-223): the model-specific
/// options a session reported for its current model.
pub fn current_model_options(
    configuration: &LiveConfiguration,
) -> Option<(String, Vec<ProviderOptionDescriptor>)> {
    let current = configuration.current_model_id.clone()?;
    // An empty report without a model select is a placeholder, not a statement about the model.
    if configuration.config_options.is_empty() && !configuration.models_from_model_select {
        return None;
    }
    let ids: HashSet<&str> = configuration
        .model_option_ids
        .iter()
        .map(String::as_str)
        .collect();
    Some((
        current,
        configuration
            .config_options
            .iter()
            .filter(|d| ids.contains(descriptor_id(d)))
            .cloned()
            .collect(),
    ))
}

/// v1 `withAcpRegistryLearnedModelOptions` (learnedModelOptions.ts:225-246): adds learned options
/// to models that are not the session's own and lack them. Options observed live win
/// over a static `_meta` opt-out.
pub fn with_learned_model_options(
    models: &[ServerProviderModel],
    learned: &BTreeMap<String, Vec<ProviderOptionDescriptor>>,
) -> Vec<ServerProviderModel> {
    models
        .iter()
        .map(|model| {
            let Some(options) = learned.get(&model.slug) else {
                return model.clone();
            };
            if model.is_custom || model.is_default == Some(true) {
                return model.clone();
            }
            let current = model
                .capabilities
                .as_ref()
                .and_then(|c| c.option_descriptors.clone())
                .unwrap_or_default();
            // Levels the model advertises itself (`_meta`) keep their place.
            let missing: Vec<ProviderOptionDescriptor> = options
                .iter()
                .filter(|o| !current.iter().any(|c| descriptor_id(c) == descriptor_id(o)))
                .cloned()
                .collect();
            if missing.is_empty() {
                return model.clone();
            }
            let merged: Vec<ProviderOptionDescriptor> =
                current.into_iter().chain(missing).collect();
            let mut next = model.clone();
            let caps = next.capabilities.get_or_insert_with(Default::default);
            let (has_r, has_f) = (
                merged.iter().any(is_reasoning_descriptor),
                merged.iter().any(is_fast_mode_descriptor),
            );
            caps.supports_reasoning = caps.supports_reasoning.or(has_r.then_some(true));
            caps.supports_fast_mode = caps.supports_fast_mode.or(has_f.then_some(true));
            caps.option_descriptors = Some(merged);
            next
        })
        .collect()
}

/// v1 enrichmentCache.ts:7: successful authenticated probes are cached this long.
pub const PROBE_SUCCESS_TTL_MS: u64 = 15 * 60 * 1_000;
/// v1 enrichmentCache.ts:8.
pub const PROBE_PROVISIONAL_TTL_MS: u64 = 30 * 1_000;

/// v1 `acpRegistryProbeTtlMs` (enrichmentCache.ts:10-13): one discovered model or fewer is
/// provisional.
pub fn probe_ttl_ms(provider: &ProviderProbeResult) -> u64 {
    if provider.models.iter().filter(|m| !m.is_custom).count() <= 1 {
        PROBE_PROVISIONAL_TTL_MS
    } else {
        PROBE_SUCCESS_TTL_MS
    }
}

#[cfg(test)]
#[path = "probe_models_tests.rs"]
mod tests;

const GENERIC_ACP_AUDIO_MIMES: [&str; 8] = [
    "audio/wav",
    "audio/mpeg",
    "audio/mp4",
    "audio/webm",
    "audio/ogg",
    "audio/flac",
    "audio/aac",
    "audio/aiff",
];

pub(crate) fn generic_acp_audio_input_capabilities() -> goat2_contracts::AudioInputCapabilities {
    goat2_contracts::AudioInputCapabilities {
        max_bytes: 20 * 1024 * 1024,
        max_total_bytes: 30 * 1024 * 1024,
        mime_types: GENERIC_ACP_AUDIO_MIMES.map(str::to_owned).into(),
    }
}

pub(super) fn apply_generic_acp_audio_capabilities(
    models: &mut [ServerProviderModel],
    prompt_audio: bool,
) {
    for model in models {
        if prompt_audio {
            let caps = model.capabilities.get_or_insert_with(Default::default);
            caps.audio_input = Some(generic_acp_audio_input_capabilities());
            caps.input_modalities
                .get_or_insert_with(Default::default)
                .audio = Some(true);
        } else if let Some(caps) = &mut model.capabilities {
            caps.audio_input = None;
            if let Some(inputs) = &mut caps.input_modalities {
                inputs.audio = None;
                if inputs.is_empty() {
                    caps.input_modalities = None;
                }
            }
        }
    }
}
