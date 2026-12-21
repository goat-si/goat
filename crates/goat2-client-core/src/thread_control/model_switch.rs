//! R-20A: Canonical `optionDescriptors` sanitizer, cross-provider option mapper, and
//! `providerInstanceId` preservation (never downgrading to `"default"`).

use std::collections::{BTreeMap, HashSet};

use goat2_contracts::{
    ModelSelection, PERSISTENCE_MODE_OPTION, ProviderInstanceId, ProviderOptionSelection,
    ProviderOptionSelectionValue,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    MAX_MODEL_SWITCH_ITEMS, MAX_MODEL_SWITCH_JSON_BYTES, ThreadControlError, check_json_size,
    trim_non_empty,
};

const COMMAND_SET_MODEL_SELECTION: &str = "thread.model-selection.set";
const COMMAND_PROVIDER_SWITCH: &str = "provider.switch";
const ULTRACODE_OPTION_ID: &str = "ultracode";
const FAST_MODE_OPTION_ID: &str = "fastMode";
const SERVICE_TIER_OPTION_ID: &str = "serviceTier";
const THINKING_OPTION_ID: &str = "thinking";
const REASONING_EFFORT_OPTION_ID: &str = "reasoningEffort";
const EFFORT_OPTION_ID: &str = "effort";

/// Canonical reasoning/effort/thinking option IDs across Codex, Claude, Gemini, Cursor, Pi, ACP.
const REASONING_OPTION_IDS: &[&str] = &[
    "reasoningEffort",
    "effort",
    "reasoning",
    "variant",
    "reasoning_effort",
    "thinking",
    "thinking_level",
    "thinkingLevel",
    "thought_level",
];

/// Classification of a model switch relative to the thread's prior provider instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSwitchKind {
    /// No prior provider instance was supplied (e.g., initial thread setup).
    Initial,
    /// Target and prior provider instances match (`thread.model-selection.set`).
    SameProvider,
    /// Target and prior provider instances differ (`provider.switch`, requires context handoff).
    CrossProvider,
}

impl ModelSwitchKind {
    pub fn command_type(self) -> &'static str {
        match self {
            Self::CrossProvider => COMMAND_PROVIDER_SWITCH,
            Self::Initial | Self::SameProvider => COMMAND_SET_MODEL_SELECTION,
        }
    }

    pub fn is_cross_provider(self) -> bool {
        matches!(self, Self::CrossProvider)
    }
}

/// One sanitized option entry ready for `ModelSelection.options`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedModelOption {
    pub id: String,
    pub value_string: Option<String>,
    pub value_bool: Option<bool>,
    pub is_bool: bool,
}

impl SanitizedModelOption {
    pub fn from_selection(sel: &ProviderOptionSelection) -> Self {
        match &sel.value {
            ProviderOptionSelectionValue::Text(text) => Self {
                id: sel.id.clone(),
                value_string: Some(text.clone()),
                value_bool: None,
                is_bool: false,
            },
            ProviderOptionSelectionValue::Flag(flag) => Self {
                id: sel.id.clone(),
                value_string: None,
                value_bool: Some(*flag),
                is_bool: true,
            },
        }
    }

    pub fn to_selection(&self) -> Option<ProviderOptionSelection> {
        let id = trim_non_empty(&self.id)?.to_owned();
        if self.is_bool {
            Some(ProviderOptionSelection {
                id,
                value: ProviderOptionSelectionValue::Flag(self.value_bool?),
            })
        } else {
            let text = trim_non_empty(self.value_string.as_deref()?)?.to_owned();
            Some(ProviderOptionSelection {
                id,
                value: ProviderOptionSelectionValue::Text(text),
            })
        }
    }
}

/// Record of an option that was renamed or value-mapped across provider descriptors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedModelOption {
    pub from_id: String,
    pub to_id: String,
    pub from_value_json: String,
    pub to_value_json: String,
}

/// Complete sanitized plan produced by [`model_switch_plan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSwitchPlan {
    pub target_model_id: String,
    pub resolved_provider_instance_id: String,
    pub prior_provider_instance_id: Option<String>,
    pub preserved_prior_provider_instance_id: bool,
    pub switch_kind: ModelSwitchKind,
    pub command_type: String,
    pub requires_handoff: bool,
    pub model_selection_json: String,
    pub sanitized_options: Vec<SanitizedModelOption>,
    pub mapped_options: Vec<MappedModelOption>,
    pub stripped_option_ids: Vec<String>,
}

#[derive(Debug, Clone)]
enum ParsedDescriptorKind {
    Select {
        options: Vec<ParsedChoice>,
        prompt_injected_values: Vec<String>,
        role_is_reasoning: bool,
    },
    Boolean {
        current_value: Option<bool>,
    },
}

#[derive(Debug, Clone)]
struct ParsedChoice {
    id: String,
    label: String,
    is_default: bool,
}

#[derive(Debug, Clone)]
struct ParsedDescriptor {
    id: String,
    kind: ParsedDescriptorKind,
}

impl ParsedDescriptor {
    fn is_reasoning_select(&self) -> bool {
        match &self.kind {
            ParsedDescriptorKind::Select {
                role_is_reasoning, ..
            } => *role_is_reasoning || is_reasoning_option_id(&self.id),
            ParsedDescriptorKind::Boolean { .. } => false,
        }
    }

    fn is_thinking_boolean(&self) -> bool {
        matches!(self.kind, ParsedDescriptorKind::Boolean { .. })
            && self.id.eq_ignore_ascii_case(THINKING_OPTION_ID)
    }

    fn selectable_choices(&self) -> Vec<&ParsedChoice> {
        match &self.kind {
            ParsedDescriptorKind::Select {
                options,
                prompt_injected_values,
                ..
            } => options
                .iter()
                .filter(|choice| {
                    let is_prompt_injected = prompt_injected_values.iter().any(|p| p == &choice.id);
                    let is_legacy_persistent = self.id == REASONING_EFFORT_OPTION_ID
                        && choice.id.eq_ignore_ascii_case("persistent");
                    !is_prompt_injected && !is_legacy_persistent
                })
                .collect(),
            ParsedDescriptorKind::Boolean { .. } => Vec::new(),
        }
    }
}

enum DescriptorsInput {
    Omitted,
    Declared(Vec<ParsedDescriptor>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EffortTier {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Max,
}

fn classify_effort_tier(raw: &str) -> Option<EffortTier> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" | "off" | "disabled" | "0" => Some(EffortTier::Off),
        "minimal" | "min" => Some(EffortTier::Minimal),
        "low" => Some(EffortTier::Low),
        "medium" | "med" | "standard" | "normal" | "default" | "auto" => Some(EffortTier::Medium),
        "high" => Some(EffortTier::High),
        "xhigh" | "max" | "extra_high" | "extrahigh" | "extra high" | "extra-high"
        | "very_high" | "highest" => Some(EffortTier::Max),
        _ => None,
    }
}

fn is_reasoning_option_id(id: &str) -> bool {
    REASONING_OPTION_IDS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(id))
}

fn normalize_real_provider_instance_id(raw: Option<&str>) -> Option<String> {
    let trimmed = raw.and_then(trim_non_empty)?;
    if trimmed.eq_ignore_ascii_case("default") {
        return None;
    }
    Some(trimmed.to_owned())
}

fn parse_requested_options(
    requested_options_json: Option<&str>,
    stripped: &mut Vec<String>,
) -> Result<Vec<ProviderOptionSelection>, ThreadControlError> {
    let Some(raw_full) = requested_options_json else {
        return Ok(Vec::new());
    };
    check_json_size(raw_full, MAX_MODEL_SWITCH_JSON_BYTES)?;
    let Some(raw) = trim_non_empty(raw_full) else {
        return Ok(Vec::new());
    };
    if raw == "null" {
        return Ok(Vec::new());
    }
    let parsed: Value =
        serde_json::from_str(raw).map_err(|err| ThreadControlError::InvalidJson {
            field: "requested_options_json".to_owned(),
            reason: err.to_string(),
        })?;
    let Some(entries) = parsed.as_array() else {
        return Err(ThreadControlError::InvalidInput {
            field: "requested_options_json".to_owned(),
            reason: "expected a JSON array of {id, value} objects".to_owned(),
        });
    };
    if entries.len() > MAX_MODEL_SWITCH_ITEMS {
        return Err(ThreadControlError::LimitExceeded {
            field: "requested_options_json".to_owned(),
            max_items: MAX_MODEL_SWITCH_ITEMS,
        });
    }

    let mut raw_valid: Vec<ProviderOptionSelection> = Vec::new();
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(id) = obj
            .get("id")
            .and_then(Value::as_str)
            .and_then(trim_non_empty)
        else {
            continue;
        };
        let Some(raw_val) = obj.get("value") else {
            raw_valid.retain(|existing| existing.id != id);
            push_unique(stripped, id);
            continue;
        };
        let parsed_val = if let Some(flag) = raw_val.as_bool() {
            ProviderOptionSelectionValue::Flag(flag)
        } else if let Some(text) = raw_val.as_str().and_then(trim_non_empty) {
            ProviderOptionSelectionValue::Text(text.to_owned())
        } else {
            raw_valid.retain(|existing| existing.id != id);
            push_unique(stripped, id);
            continue;
        };
        stripped.retain(|existing| existing != id);
        raw_valid.retain(|existing| existing.id != id);
        raw_valid.push(ProviderOptionSelection {
            id: id.to_owned(),
            value: parsed_val,
        });
    }
    Ok(raw_valid)
}

fn parse_option_descriptors(
    option_descriptors_json: Option<&str>,
) -> Result<DescriptorsInput, ThreadControlError> {
    let Some(raw_full) = option_descriptors_json else {
        return Ok(DescriptorsInput::Omitted);
    };
    check_json_size(raw_full, MAX_MODEL_SWITCH_JSON_BYTES)?;
    let Some(raw) = trim_non_empty(raw_full) else {
        return Ok(DescriptorsInput::Omitted);
    };
    if raw == "null" {
        return Ok(DescriptorsInput::Omitted);
    }
    let parsed: Value =
        serde_json::from_str(raw).map_err(|err| ThreadControlError::InvalidJson {
            field: "option_descriptors_json".to_owned(),
            reason: err.to_string(),
        })?;
    let Some(entries) = parsed.as_array() else {
        return Err(ThreadControlError::InvalidInput {
            field: "option_descriptors_json".to_owned(),
            reason: "expected a JSON array of ProviderOptionDescriptor objects".to_owned(),
        });
    };
    if entries.len() > MAX_MODEL_SWITCH_ITEMS {
        return Err(ThreadControlError::LimitExceeded {
            field: "option_descriptors_json".to_owned(),
            max_items: MAX_MODEL_SWITCH_ITEMS,
        });
    }

    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(id) = obj
            .get("id")
            .and_then(Value::as_str)
            .and_then(trim_non_empty)
        else {
            continue;
        };
        let Some(kind_str) = obj
            .get("type")
            .and_then(Value::as_str)
            .and_then(trim_non_empty)
        else {
            continue;
        };
        match kind_str.to_ascii_lowercase().as_str() {
            "boolean" => out.push(ParsedDescriptor {
                id: id.to_owned(),
                kind: ParsedDescriptorKind::Boolean {
                    current_value: obj.get("currentValue").and_then(Value::as_bool),
                },
            }),
            "select" => {
                let Some(raw_choices) = obj.get("options").and_then(Value::as_array) else {
                    continue;
                };
                let choices = raw_choices
                    .iter()
                    .filter_map(Value::as_object)
                    .filter_map(|c_obj| {
                        let cid = c_obj
                            .get("id")
                            .and_then(Value::as_str)
                            .and_then(trim_non_empty)?;
                        let clabel = c_obj
                            .get("label")
                            .and_then(Value::as_str)
                            .and_then(trim_non_empty)
                            .unwrap_or(cid);
                        let is_default = c_obj
                            .get("isDefault")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        Some(ParsedChoice {
                            id: cid.to_owned(),
                            label: clabel.to_owned(),
                            is_default,
                        })
                    })
                    .collect();
                let prompt_injected_values = obj
                    .get("promptInjectedValues")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .filter_map(trim_non_empty)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let role_is_reasoning = obj
                    .get("role")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r.trim().eq_ignore_ascii_case("reasoning"));
                out.push(ParsedDescriptor {
                    id: id.to_owned(),
                    kind: ParsedDescriptorKind::Select {
                        options: choices,
                        prompt_injected_values,
                        role_is_reasoning,
                    },
                });
            }
            _ => {}
        }
    }
    Ok(DescriptorsInput::Declared(out))
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_owned());
    }
}

fn value_to_json_string(value: &ProviderOptionSelectionValue) -> String {
    match value {
        ProviderOptionSelectionValue::Flag(b) => b.to_string(),
        ProviderOptionSelectionValue::Text(s) => {
            serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
        }
    }
}

fn match_select_choice(
    descriptor: &ParsedDescriptor,
    raw_value: &str,
    allow_tier_alias: bool,
) -> Option<String> {
    let choices = descriptor.selectable_choices();
    if let Some(exact) = choices.iter().find(|c| c.id == raw_value) {
        return Some(exact.id.clone());
    }
    if let Some(ci) = choices
        .iter()
        .find(|c| c.id.eq_ignore_ascii_case(raw_value))
    {
        return Some(ci.id.clone());
    }
    if allow_tier_alias && let Some(tier) = classify_effort_tier(raw_value) {
        if let Some(mapped) = choices
            .iter()
            .find(|c| classify_effort_tier(&c.id) == Some(tier))
        {
            return Some(mapped.id.clone());
        }
        if let Some(mapped) = choices
            .iter()
            .find(|c| classify_effort_tier(&c.label) == Some(tier))
        {
            return Some(mapped.id.clone());
        }
    }
    None
}

fn map_fast_mode_to_service_tier(descriptor: &ParsedDescriptor, fast_on: bool) -> Option<String> {
    let choices = descriptor.selectable_choices();
    if fast_on {
        choices
            .iter()
            .find(|c| c.id.eq_ignore_ascii_case("fast") || c.label.eq_ignore_ascii_case("fast"))
            .or_else(|| {
                choices.iter().find(|c| {
                    c.id.eq_ignore_ascii_case("priority")
                        || c.id.to_ascii_lowercase().contains("fast")
                        || c.label.to_ascii_lowercase().contains("fast")
                })
            })
            .map(|c| c.id.clone())
    } else {
        choices
            .iter()
            .find(|c| c.is_default)
            .or_else(|| {
                choices.iter().find(|c| {
                    c.id.eq_ignore_ascii_case("default")
                        || c.id.eq_ignore_ascii_case("standard")
                        || c.label.eq_ignore_ascii_case("standard")
                })
            })
            .map(|c| c.id.clone())
    }
}

fn map_service_tier_to_fast_mode(raw_tier: &str) -> Option<bool> {
    let lower = raw_tier.trim().to_ascii_lowercase();
    if lower == "fast" || lower == "ultrafast" || lower == "priority" || lower.contains("fast") {
        return Some(true);
    }
    if lower == "default" || lower == "standard" || lower == "normal" {
        return Some(false);
    }
    None
}

fn expand_legacy_options(
    requested: Vec<ProviderOptionSelection>,
    descriptors: &[ParsedDescriptor],
    mapped: &mut Vec<MappedModelOption>,
    stripped: &mut Vec<String>,
) -> Vec<ProviderOptionSelection> {
    let has_ultracode_bool = descriptors.iter().any(|d| {
        d.id == ULTRACODE_OPTION_ID && matches!(d.kind, ParsedDescriptorKind::Boolean { .. })
    });
    let effort_select_desc = descriptors.iter().find(|d| {
        d.id == EFFORT_OPTION_ID && matches!(d.kind, ParsedDescriptorKind::Select { .. })
    });
    let has_persistence_bool = descriptors.iter().any(|d| {
        d.id == PERSISTENCE_MODE_OPTION && matches!(d.kind, ParsedDescriptorKind::Boolean { .. })
    });
    let explicit_ids: HashSet<String> = requested.iter().map(|opt| opt.id.clone()).collect();
    let mut expanded = Vec::with_capacity(requested.len() + 2);

    for opt in requested {
        if has_ultracode_bool
            && opt.id == EFFORT_OPTION_ID
            && matches!(&opt.value, ProviderOptionSelectionValue::Text(v) if v.eq_ignore_ascii_case(ULTRACODE_OPTION_ID))
        {
            if let Some(desc) = effort_select_desc
                && let Some(resolved_choice) = match_select_choice(desc, "xhigh", true)
                    .or_else(|| desc.selectable_choices().last().map(|c| c.id.clone()))
            {
                let to_val = ProviderOptionSelectionValue::Text(resolved_choice);
                expanded.push(ProviderOptionSelection {
                    id: EFFORT_OPTION_ID.to_owned(),
                    value: to_val.clone(),
                });
                mapped.push(MappedModelOption {
                    from_id: EFFORT_OPTION_ID.to_owned(),
                    to_id: EFFORT_OPTION_ID.to_owned(),
                    from_value_json: "\"ultracode\"".to_owned(),
                    to_value_json: value_to_json_string(&to_val),
                });
            } else {
                push_unique(stripped, EFFORT_OPTION_ID);
            }
            if !explicit_ids.contains(ULTRACODE_OPTION_ID) {
                expanded.push(ProviderOptionSelection {
                    id: ULTRACODE_OPTION_ID.to_owned(),
                    value: ProviderOptionSelectionValue::Flag(true),
                });
                mapped.push(MappedModelOption {
                    from_id: EFFORT_OPTION_ID.to_owned(),
                    to_id: ULTRACODE_OPTION_ID.to_owned(),
                    from_value_json: "\"ultracode\"".to_owned(),
                    to_value_json: "true".to_owned(),
                });
            }
            continue;
        }
        if has_persistence_bool
            && opt.id == REASONING_EFFORT_OPTION_ID
            && matches!(&opt.value, ProviderOptionSelectionValue::Text(v) if v.eq_ignore_ascii_case("persistent"))
        {
            if !explicit_ids.contains(PERSISTENCE_MODE_OPTION) {
                expanded.push(ProviderOptionSelection {
                    id: PERSISTENCE_MODE_OPTION.to_owned(),
                    value: ProviderOptionSelectionValue::Flag(true),
                });
                mapped.push(MappedModelOption {
                    from_id: REASONING_EFFORT_OPTION_ID.to_owned(),
                    to_id: PERSISTENCE_MODE_OPTION.to_owned(),
                    from_value_json: "\"persistent\"".to_owned(),
                    to_value_json: "true".to_owned(),
                });
            }
            continue;
        }
        expanded.push(opt);
    }
    expanded
}

fn sanitize_against_descriptors(
    requested: Vec<ProviderOptionSelection>,
    descriptors: &[ParsedDescriptor],
    mapped: &mut Vec<MappedModelOption>,
    stripped: &mut Vec<String>,
) -> Vec<ProviderOptionSelection> {
    let expanded = expand_legacy_options(requested, descriptors, mapped, stripped);

    let target_reasoning_select = descriptors
        .iter()
        .find(|d| {
            matches!(
                d.kind,
                ParsedDescriptorKind::Select {
                    role_is_reasoning: true,
                    ..
                }
            )
        })
        .or_else(|| descriptors.iter().find(|d| d.is_reasoning_select()));
    let target_thinking_bool = descriptors.iter().find(|d| d.is_thinking_boolean());
    let target_fast_mode = descriptors.iter().find(|d| {
        d.id == FAST_MODE_OPTION_ID && matches!(d.kind, ParsedDescriptorKind::Boolean { .. })
    });
    let target_service_tier = descriptors.iter().find(|d| {
        d.id == SERVICE_TIER_OPTION_ID && matches!(d.kind, ParsedDescriptorKind::Select { .. })
    });

    let mut resolved_by_id: BTreeMap<String, ProviderOptionSelectionValue> = BTreeMap::new();
    let mut unmatched: Vec<ProviderOptionSelection> = Vec::new();

    for opt in expanded {
        if let Some(desc) = descriptors.iter().find(|d| d.id == opt.id) {
            match (&desc.kind, &opt.value) {
                (
                    ParsedDescriptorKind::Boolean { .. },
                    ProviderOptionSelectionValue::Flag(flag),
                ) => {
                    resolved_by_id
                        .insert(desc.id.clone(), ProviderOptionSelectionValue::Flag(*flag));
                }
                (
                    ParsedDescriptorKind::Select { .. },
                    ProviderOptionSelectionValue::Text(raw_text),
                ) => {
                    if let Some(choice_id) =
                        match_select_choice(desc, raw_text, desc.is_reasoning_select())
                    {
                        if choice_id != *raw_text {
                            mapped.push(MappedModelOption {
                                from_id: opt.id.clone(),
                                to_id: desc.id.clone(),
                                from_value_json: value_to_json_string(&opt.value),
                                to_value_json: value_to_json_string(
                                    &ProviderOptionSelectionValue::Text(choice_id.clone()),
                                ),
                            });
                        }
                        resolved_by_id.insert(
                            desc.id.clone(),
                            ProviderOptionSelectionValue::Text(choice_id),
                        );
                    } else {
                        push_unique(stripped, &opt.id);
                    }
                }
                _ => push_unique(stripped, &opt.id),
            }
        } else {
            unmatched.push(opt);
        }
    }

    for opt in unmatched {
        if is_reasoning_option_id(&opt.id) {
            match &opt.value {
                ProviderOptionSelectionValue::Text(raw_text) => {
                    if let Some(target_desc) = target_reasoning_select {
                        if !resolved_by_id.contains_key(&target_desc.id)
                            && let Some(choice_id) =
                                match_select_choice(target_desc, raw_text, true)
                        {
                            let new_val = ProviderOptionSelectionValue::Text(choice_id);
                            mapped.push(MappedModelOption {
                                from_id: opt.id.clone(),
                                to_id: target_desc.id.clone(),
                                from_value_json: value_to_json_string(&opt.value),
                                to_value_json: value_to_json_string(&new_val),
                            });
                            resolved_by_id.insert(target_desc.id.clone(), new_val);
                            continue;
                        }
                    } else if let Some(thinking_desc) = target_thinking_bool
                        && !resolved_by_id.contains_key(&thinking_desc.id)
                        && let Some(tier) = classify_effort_tier(raw_text)
                    {
                        let flag = !matches!(tier, EffortTier::Off);
                        let new_val = ProviderOptionSelectionValue::Flag(flag);
                        mapped.push(MappedModelOption {
                            from_id: opt.id.clone(),
                            to_id: thinking_desc.id.clone(),
                            from_value_json: value_to_json_string(&opt.value),
                            to_value_json: value_to_json_string(&new_val),
                        });
                        resolved_by_id.insert(thinking_desc.id.clone(), new_val);
                        continue;
                    }
                    push_unique(stripped, &opt.id);
                    continue;
                }
                ProviderOptionSelectionValue::Flag(false) => {
                    if let Some(target_desc) = target_reasoning_select
                        && !resolved_by_id.contains_key(&target_desc.id)
                        && let Some(choice_id) = match_select_choice(target_desc, "off", true)
                    {
                        let new_val = ProviderOptionSelectionValue::Text(choice_id);
                        mapped.push(MappedModelOption {
                            from_id: opt.id.clone(),
                            to_id: target_desc.id.clone(),
                            from_value_json: "false".to_owned(),
                            to_value_json: value_to_json_string(&new_val),
                        });
                        resolved_by_id.insert(target_desc.id.clone(), new_val);
                        continue;
                    }
                    push_unique(stripped, &opt.id);
                    continue;
                }
                ProviderOptionSelectionValue::Flag(true) => {
                    push_unique(stripped, &opt.id);
                    continue;
                }
            }
        }

        if opt.id == FAST_MODE_OPTION_ID
            && let ProviderOptionSelectionValue::Flag(fast_on) = opt.value
        {
            if let Some(tier_desc) = target_service_tier
                && !resolved_by_id.contains_key(&tier_desc.id)
                && let Some(choice_id) = map_fast_mode_to_service_tier(tier_desc, fast_on)
            {
                let new_val = ProviderOptionSelectionValue::Text(choice_id);
                mapped.push(MappedModelOption {
                    from_id: opt.id.clone(),
                    to_id: tier_desc.id.clone(),
                    from_value_json: fast_on.to_string(),
                    to_value_json: value_to_json_string(&new_val),
                });
                resolved_by_id.insert(tier_desc.id.clone(), new_val);
                continue;
            }
            push_unique(stripped, &opt.id);
            continue;
        }

        if opt.id == SERVICE_TIER_OPTION_ID
            && let ProviderOptionSelectionValue::Text(raw_tier) = &opt.value
        {
            if let Some(fast_desc) = target_fast_mode
                && !resolved_by_id.contains_key(&fast_desc.id)
                && let Some(fast_on) = map_service_tier_to_fast_mode(raw_tier)
            {
                let new_val = ProviderOptionSelectionValue::Flag(fast_on);
                mapped.push(MappedModelOption {
                    from_id: opt.id.clone(),
                    to_id: fast_desc.id.clone(),
                    from_value_json: value_to_json_string(&opt.value),
                    to_value_json: fast_on.to_string(),
                });
                resolved_by_id.insert(fast_desc.id.clone(), new_val);
                continue;
            }
            push_unique(stripped, &opt.id);
            continue;
        }

        push_unique(stripped, &opt.id);
    }

    if let Some(fast_desc) = target_fast_mode
        && matches!(
            fast_desc.kind,
            ParsedDescriptorKind::Boolean {
                current_value: Some(true)
            }
        )
        && !resolved_by_id.contains_key(FAST_MODE_OPTION_ID)
    {
        resolved_by_id.insert(
            FAST_MODE_OPTION_ID.to_owned(),
            ProviderOptionSelectionValue::Flag(false),
        );
    }

    let mut ordered = Vec::with_capacity(resolved_by_id.len());
    for desc in descriptors {
        if let Some(value) = resolved_by_id.remove(&desc.id) {
            ordered.push(ProviderOptionSelection {
                id: desc.id.clone(),
                value,
            });
        }
    }
    ordered
}

/// Plans a canonical model switch: resolves and preserves real `providerInstanceId` (never
/// downgrading to `"default"`), classifies same-provider vs cross-provider switch, sanitizes and
/// maps incompatible provider options against `optionDescriptors`, and emits canonical wire
/// `ModelSelection` JSON.
pub fn model_switch_plan(
    target_model_id: &str,
    target_provider_instance_id: Option<&str>,
    prior_provider_instance_id: Option<&str>,
    requested_options_json: Option<&str>,
    option_descriptors_json: Option<&str>,
) -> Result<ModelSwitchPlan, ThreadControlError> {
    let model = trim_non_empty(target_model_id)
        .ok_or_else(|| ThreadControlError::InvalidInput {
            field: "target_model_id".to_owned(),
            reason: "must be a non-empty model slug".to_owned(),
        })?
        .to_owned();

    let prior = normalize_real_provider_instance_id(prior_provider_instance_id);
    let (resolved_provider, preserved_prior) =
        match normalize_real_provider_instance_id(target_provider_instance_id) {
            Some(explicit) => (explicit, false),
            None => match prior.clone() {
                Some(inherited) => (inherited, true),
                None => return Err(ThreadControlError::MissingProviderInstanceId),
            },
        };

    let switch_kind = match prior.as_deref() {
        None => ModelSwitchKind::Initial,
        Some(prev) if prev == resolved_provider => ModelSwitchKind::SameProvider,
        Some(_) => ModelSwitchKind::CrossProvider,
    };

    let mut stripped_option_ids = Vec::new();
    let mut mapped_options = Vec::new();
    let requested = parse_requested_options(requested_options_json, &mut stripped_option_ids)?;
    let descriptors = parse_option_descriptors(option_descriptors_json)?;

    let sanitized_selections = match descriptors {
        DescriptorsInput::Declared(desc_list) => sanitize_against_descriptors(
            requested,
            &desc_list,
            &mut mapped_options,
            &mut stripped_option_ids,
        ),
        DescriptorsInput::Omitted => {
            if switch_kind.is_cross_provider() {
                for opt in &requested {
                    push_unique(&mut stripped_option_ids, &opt.id);
                }
                Vec::new()
            } else {
                requested
            }
        }
    };

    let wire_selection = ModelSelection {
        instance_id: ProviderInstanceId::new(resolved_provider.clone()),
        model: model.clone(),
        options: (!sanitized_selections.is_empty()).then_some(sanitized_selections.clone()),
    };
    let model_selection_json =
        serde_json::to_string(&wire_selection).map_err(|err| ThreadControlError::InvalidJson {
            field: "model_selection".to_owned(),
            reason: err.to_string(),
        })?;

    let sanitized_options = sanitized_selections
        .iter()
        .map(SanitizedModelOption::from_selection)
        .collect();

    Ok(ModelSwitchPlan {
        target_model_id: model,
        resolved_provider_instance_id: resolved_provider,
        prior_provider_instance_id: prior,
        preserved_prior_provider_instance_id: preserved_prior,
        switch_kind,
        command_type: switch_kind.command_type().to_owned(),
        requires_handoff: switch_kind.is_cross_provider(),
        model_selection_json,
        sanitized_options,
        mapped_options,
        stripped_option_ids,
    })
}

/// Convenience helper returning only the canonical sanitized `ModelSelection` JSON string.
pub fn sanitize_model_options(
    target_model_id: &str,
    target_provider_instance_id: Option<&str>,
    prior_provider_instance_id: Option<&str>,
    requested_options_json: Option<&str>,
    option_descriptors_json: Option<&str>,
) -> Result<String, ThreadControlError> {
    model_switch_plan(
        target_model_id,
        target_provider_instance_id,
        prior_provider_instance_id,
        requested_options_json,
        option_descriptors_json,
    )
    .map(|plan| plan.model_selection_json)
}

fn canonical_selection_options(
    sel: &ModelSelection,
) -> BTreeMap<&str, &ProviderOptionSelectionValue> {
    let mut map = BTreeMap::new();
    if let Some(opts) = &sel.options {
        for opt in opts {
            if opt.id == FAST_MODE_OPTION_ID
                && matches!(opt.value, ProviderOptionSelectionValue::Flag(false))
            {
                continue;
            }
            map.insert(opt.id.as_str(), &opt.value);
        }
    }
    map
}

/// Canonical order-insensitive structural comparison of two `ModelSelection` values
/// (matching `packages/shared/src/model.ts` `draftModelPickMatchesThread`, treating absent
/// `fastMode` and `fastMode: false` as equivalent).
pub fn model_selections_match(left: &ModelSelection, right: &ModelSelection) -> bool {
    if left.instance_id != right.instance_id || left.model != right.model {
        return false;
    }
    canonical_selection_options(left) == canonical_selection_options(right)
}
