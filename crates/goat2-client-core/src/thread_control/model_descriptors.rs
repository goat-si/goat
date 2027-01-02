//! Option descriptors of the target model: parsing of every catalog shape and matching of requested
//! values against the choices a descriptor offers.

use goat2_contracts::PERSISTENCE_MODE_OPTION;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    MAX_MODEL_SWITCH_ITEMS, MAX_MODEL_SWITCH_JSON_BYTES, ThreadControlError, check_json_size,
    parse_json, trim_non_empty,
};

pub(super) const ULTRACODE_OPTION_ID: &str = "ultracode";
pub(super) const FAST_MODE_OPTION_ID: &str = "fastMode";
pub(super) const SERVICE_TIER_OPTION_ID: &str = "serviceTier";
const SPEED_OPTION_ID: &str = "speed";
const ADDITIONAL_SPEED_TIERS_OPTION_ID: &str = "additionalSpeedTiers";
const THINKING_OPTION_ID: &str = "thinking";
pub(super) const REASONING_EFFORT_OPTION_ID: &str = "reasoningEffort";
pub(super) const PERSISTENT_VALUE: &str = "persistent";
const DESCRIPTORS_FIELD: &str = "option_descriptors_json";
const MODEL_CAPABILITIES_FIELD: &str = "model_json";

const FAST_SERVICE_TIER_IDS: &[&str] = &["fast", "ultrafast", "priority"];
const FAST_SPEED_TIER_IDS: &[&str] = &["fast", "ultrafast"];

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
    "thoughtLevel",
];

#[derive(Debug, Clone)]
pub(super) enum ParsedDescriptorKind {
    Select {
        options: Vec<ParsedChoice>,
        current_value: Option<String>,
        prompt_injected_values: Vec<String>,
        role_is_reasoning: bool,
        /// The descriptor lists no choices at all, so any value is passed on.
        free_form: bool,
    },
    Boolean {
        current_value: Option<bool>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct ParsedChoice {
    pub(super) id: String,
    label: String,
    is_default: bool,
}

#[derive(Debug, Clone)]
pub(super) struct ParsedDescriptor {
    pub(super) id: String,
    pub(super) kind: ParsedDescriptorKind,
    /// A separate persistenceMode descriptor replaces the legacy "persistent" effort choice.
    hides_persistent_choice: bool,
}

impl ParsedDescriptor {
    pub(super) fn is_boolean(&self) -> bool {
        matches!(self.kind, ParsedDescriptorKind::Boolean { .. })
    }

    pub(super) fn is_reasoning_select(&self) -> bool {
        match &self.kind {
            ParsedDescriptorKind::Select {
                role_is_reasoning, ..
            } => *role_is_reasoning || is_reasoning_option_id(&self.id),
            ParsedDescriptorKind::Boolean { .. } => false,
        }
    }

    pub(super) fn is_thinking_boolean(&self) -> bool {
        self.is_boolean() && self.id.eq_ignore_ascii_case(THINKING_OPTION_ID)
    }

    pub(super) fn is_fast_boolean(&self) -> bool {
        self.is_boolean() && is_fast_option_id(&self.id)
    }

    pub(super) fn is_speed_select(&self) -> bool {
        !self.is_boolean() && is_speed_option_id(&self.id)
    }

    pub(super) fn selectable_choices(&self) -> Vec<&ParsedChoice> {
        match &self.kind {
            ParsedDescriptorKind::Select {
                options,
                prompt_injected_values,
                ..
            } => options
                .iter()
                .filter(|choice| {
                    let is_prompt_injected = prompt_injected_values.iter().any(|p| p == &choice.id);
                    let is_legacy_persistent = self.hides_persistent_choice
                        && self.id == REASONING_EFFORT_OPTION_ID
                        && choice.id.eq_ignore_ascii_case(PERSISTENT_VALUE);
                    !is_prompt_injected && !is_legacy_persistent
                })
                .collect(),
            ParsedDescriptorKind::Boolean { .. } => Vec::new(),
        }
    }

    /// The choice id for a requested value: by id, then by label, then (for reasoning) by effort
    /// tier. Case does not matter.
    pub(super) fn match_choice(&self, raw_value: &str, allow_tier_alias: bool) -> Option<String> {
        if matches!(
            self.kind,
            ParsedDescriptorKind::Select {
                free_form: true,
                ..
            }
        ) {
            return allow_tier_alias
                .then(|| canonical_effort(raw_value))
                .flatten()
                .or(Some(raw_value))
                .map(str::to_owned);
        }
        let choices = self.selectable_choices();
        let by = |test: &dyn Fn(&ParsedChoice) -> bool| {
            choices.iter().find(|c| test(c)).map(|c| c.id.clone())
        };
        let by_tier = |tier: EffortTier| {
            by(&|c| classify_effort_tier(&c.id) == Some(tier))
                .or_else(|| by(&|c| classify_effort_tier(&c.label) == Some(tier)))
        };
        by(&|c| c.id == raw_value)
            .or_else(|| by(&|c| c.id.eq_ignore_ascii_case(raw_value)))
            .or_else(|| by(&|c| c.label.to_lowercase() == raw_value.to_lowercase()))
            .or_else(|| {
                let tier = classify_effort_tier(raw_value).filter(|_| allow_tier_alias)?;
                // Low falls back to Minimal (LiveGoatCoreClientComposerConfig.swift
                // matchEffortChoice).
                by_tier(tier).or_else(|| {
                    (tier == EffortTier::Low)
                        .then(|| by_tier(EffortTier::Minimal))
                        .flatten()
                })
            })
    }

    /// The flag a text value means for this boolean descriptor.
    pub(super) fn match_flag(&self, raw_value: &str) -> Option<bool> {
        match raw_value.to_ascii_lowercase().as_str() {
            "true" | "on" => return Some(true),
            "false" | "off" => return Some(false),
            _ => {}
        }
        if self.is_fast_boolean() {
            map_service_tier_to_fast_mode(raw_value)
        } else if self.is_thinking_boolean() {
            classify_effort_tier(raw_value).map(|tier| tier != EffortTier::Off)
        } else if self.id == PERSISTENCE_MODE_OPTION {
            raw_value
                .eq_ignore_ascii_case(PERSISTENT_VALUE)
                .then_some(true)
        } else {
            None
        }
    }
}

/// What the caller knows about the options of the target model.
pub(super) enum DescriptorsInput {
    /// Nothing is known.
    Omitted,
    /// The model lists its options.
    Declared(Vec<ParsedDescriptor>),
    /// A catalog model without option descriptors: only its reasoning flag is known.
    ReasoningFlag(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EffortTier {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Max,
}

pub(super) fn classify_effort_tier(raw: &str) -> Option<EffortTier> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" | "off" | "disabled" | "0" => Some(EffortTier::Off),
        "minimal" | "min" => Some(EffortTier::Minimal),
        "low" => Some(EffortTier::Low),
        "medium" | "med" | "standard" | "normal" | "default" | "auto" => Some(EffortTier::Medium),
        "high" => Some(EffortTier::High),
        "xhigh" | "max" | "extra_high" | "extrahigh" | "extra high" | "extra-high"
        | "very_high" | "highest" | "ultrabrowse" => Some(EffortTier::Max),
        _ => None,
    }
}

/// Wire effort of a label or alias when no choices are listed (ModelSwitchOptionsSanitizer.kt
/// EFFORT_WIRE_ALIASES).
pub(super) fn canonical_effort(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "minimal" | "min" => Some("minimal"),
        "low" => Some("low"),
        "medium" | "med" => Some("medium"),
        "high" => Some("high"),
        "xhigh" | "extra high" | "extra_high" | "extra-high" => Some("xhigh"),
        "max" => Some("max"),
        "ultrabrowse" => Some("ultrabrowse"),
        _ => None,
    }
}

pub(super) fn is_reasoning_option_id(id: &str) -> bool {
    REASONING_OPTION_IDS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(id))
}

pub(super) fn is_fast_option_id(id: &str) -> bool {
    id.eq_ignore_ascii_case(FAST_MODE_OPTION_ID) || id.eq_ignore_ascii_case(SPEED_OPTION_ID)
}

pub(super) fn is_speed_option_id(id: &str) -> bool {
    id.eq_ignore_ascii_case(SERVICE_TIER_OPTION_ID) || id.eq_ignore_ascii_case(SPEED_OPTION_ID)
}

/// Reads the options of the target model from either
/// - a JSON array of option descriptors, or
/// - a catalog model object: capabilities.optionDescriptors, optionDescriptors or options, with
///   supportsReasoning or supportsReasoningEffort for models that list no descriptors.
///
/// An empty list in a model object counts as not listed when the reasoning flag is true, because
/// ComposerModelOption.optionDescriptors (Swift) cannot tell the two apart.
pub(super) fn parse_option_descriptors(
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
    let parsed: Value = parse_json(raw, DESCRIPTORS_FIELD, MAX_MODEL_SWITCH_JSON_BYTES)?;
    let Some(model) = parsed.as_object() else {
        return parse_descriptor_list(&parsed).map(DescriptorsInput::Declared);
    };

    let capabilities = model.get("capabilities").and_then(Value::as_object);
    let listed = [
        capabilities.and_then(|caps| caps.get("optionDescriptors")),
        model.get("optionDescriptors"),
        model.get("options"),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.is_null())
    .map(parse_descriptor_list)
    .transpose()?;
    let flags: Vec<bool> = [Some(model), capabilities]
        .into_iter()
        .flatten()
        .flat_map(|obj| {
            [
                obj.get("supportsReasoning"),
                obj.get("supportsReasoningEffort"),
            ]
        })
        .filter_map(|flag| flag.and_then(Value::as_bool))
        .collect();
    let supports_reasoning = flags.contains(&true);

    Ok(match listed {
        Some(list) if !list.is_empty() || !supports_reasoning => DescriptorsInput::Declared(list),
        _ if capabilities.is_some() || !flags.is_empty() => {
            DescriptorsInput::ReasoningFlag(supports_reasoning)
        }
        _ => DescriptorsInput::Omitted,
    })
}

fn parse_descriptor_list(list: &Value) -> Result<Vec<ParsedDescriptor>, ThreadControlError> {
    let Some(entries) = list.as_array() else {
        return Err(ThreadControlError::InvalidInput {
            field: DESCRIPTORS_FIELD.to_owned(),
            reason: "expected ProviderOptionDescriptor objects in a JSON array or a model object"
                .to_owned(),
        });
    };
    if entries.len() > MAX_MODEL_SWITCH_ITEMS {
        return Err(ThreadControlError::LimitExceeded {
            field: DESCRIPTORS_FIELD.to_owned(),
            max_items: MAX_MODEL_SWITCH_ITEMS,
        });
    }
    let mut descriptors: Vec<ParsedDescriptor> = entries
        .iter()
        .filter_map(Value::as_object)
        .filter_map(parse_descriptor)
        .collect();
    let has_persistence_mode = descriptors
        .iter()
        .any(|d| d.id == PERSISTENCE_MODE_OPTION && d.is_boolean());
    for descriptor in &mut descriptors {
        descriptor.hides_persistent_choice = has_persistence_mode;
    }
    Ok(descriptors)
}

fn str_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .and_then(trim_non_empty)
}

fn parse_descriptor(obj: &Map<String, Value>) -> Option<ParsedDescriptor> {
    let id = str_field(obj, "id")?;
    let choices = ["options", "values"]
        .into_iter()
        .find_map(|key| obj.get(key).and_then(Value::as_array));
    let current_value = obj.get("currentValue").and_then(Value::as_bool);
    let is_boolean = match str_field(obj, "type") {
        Some(kind) if kind.eq_ignore_ascii_case("boolean") => true,
        Some(kind) if kind.eq_ignore_ascii_case("select") => false,
        Some(_) => return None,
        None => {
            choices.is_none()
                && (current_value.is_some()
                    || [
                        FAST_MODE_OPTION_ID,
                        PERSISTENCE_MODE_OPTION,
                        ULTRACODE_OPTION_ID,
                        THINKING_OPTION_ID,
                    ]
                    .contains(&id))
        }
    };
    let kind = if is_boolean {
        ParsedDescriptorKind::Boolean { current_value }
    } else {
        ParsedDescriptorKind::Select {
            options: choices
                .into_iter()
                .flatten()
                .filter_map(parse_choice)
                .collect(),
            current_value: str_field(obj, "currentValue").map(str::to_owned),
            prompt_injected_values: obj
                .get("promptInjectedValues")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(trim_non_empty)
                .map(str::to_owned)
                .collect(),
            role_is_reasoning: str_field(obj, "role")
                .is_some_and(|role| role.eq_ignore_ascii_case("reasoning")),
            free_form: choices.is_none(),
        }
    };
    Some(ParsedDescriptor {
        id: id.to_owned(),
        kind,
        hides_persistent_choice: false,
    })
}

/// A choice is an object with id, value or label, or just its id as a string.
fn parse_choice(choice: &Value) -> Option<ParsedChoice> {
    if let Some(id) = choice.as_str().and_then(trim_non_empty) {
        return Some(ParsedChoice {
            id: id.to_owned(),
            label: id.to_owned(),
            is_default: false,
        });
    }
    let obj = choice.as_object()?;
    let id = ["id", "value", "label"]
        .into_iter()
        .find_map(|key| str_field(obj, key))?;
    Some(ParsedChoice {
        id: id.to_owned(),
        label: str_field(obj, "label").unwrap_or(id).to_owned(),
        is_default: obj
            .get("isDefault")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub(super) fn map_fast_mode_to_service_tier(
    descriptor: &ParsedDescriptor,
    fast_on: bool,
) -> Option<String> {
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

pub(super) fn map_service_tier_to_fast_mode(raw_tier: &str) -> Option<bool> {
    let lower = raw_tier.trim().to_ascii_lowercase();
    if lower == "priority" || lower.contains("fast") {
        return Some(true);
    }
    if lower == "default" || lower == "standard" || lower == "normal" {
        return Some(false);
    }
    None
}

/// One selectable reasoning effort stop projected from a model's reasoning option descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEffortOption {
    pub id: String,
    pub label: String,
    pub is_default: bool,
}

/// Normalized capability summary projected from a catalog model or capabilities object.
/// Matches `@goat2/client`'s `ModelCapabilitySummary` 1:1 across Web, iOS, and Android.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilitySummary {
    pub context_label: Option<String>,
    pub max_output_label: Option<String>,
    /// Ordered subset of `"image"`, `"video"`, `"audio"`, `"pdf"`.
    pub modalities: Vec<String>,
    pub has_image: bool,
    pub has_video: bool,
    pub has_audio: bool,
    pub has_pdf: bool,
    pub has_reasoning: bool,
    pub has_fast: bool,
    pub has_web_search: bool,
    pub has_multi_agent: bool,
    pub is_retiring: bool,
    pub upgrade_target_slug: Option<String>,
    pub effort_options: Vec<ModelEffortOption>,
    pub default_effort_id: Option<String>,
    pub has_explicit_option_descriptors: bool,
}

/// Format a token count (context window or max output) into a compact typographic badge
/// (`"1M"`, `"512K"`, `"200K"`, `"1.5M"`). Matches `formatContextWindowTokens` in `@goat2/client`.
pub fn format_context_window_tokens(tokens: Option<u64>) -> Option<String> {
    let tokens = tokens.filter(|&n| n > 0)?;
    if tokens >= 1_000_000 {
        if tokens >= 1_048_576 && tokens % 1_048_576 == 0 {
            return Some(format!("{}M", tokens / 1_048_576));
        }
        if tokens % 1_000_000 == 0 {
            return Some(format!("{}M", tokens / 1_000_000));
        }
        let millions = tokens as f64 / 1_000_000.0;
        let formatted = format!("{millions:.1}");
        return Some(format!(
            "{}M",
            formatted.strip_suffix(".0").unwrap_or(&formatted)
        ));
    }
    if tokens >= 1_000 {
        let k = if tokens % 1_000 != 0 && tokens % 1_024 == 0 {
            tokens / 1_024
        } else {
            ((tokens as f64) / 1_000.0).round() as u64
        };
        return Some(format!("{k}K"));
    }
    Some(tokens.to_string())
}

fn positive_u64_field(obj: &Map<String, Value>, key: &str) -> Option<u64> {
    let val = obj.get(key)?;
    if let Some(n) = val.as_u64() {
        return (n > 0).then_some(n);
    }
    if let Some(f) = val.as_f64()
        && f.is_finite()
        && f > 0.0
        && f <= (u64::MAX as f64)
    {
        let rounded = f.round() as u64;
        return (rounded > 0).then_some(rounded);
    }
    None
}

fn has_fast_speed_tier_value(value: Option<&Value>) -> bool {
    let Some(items) = value.and_then(Value::as_array) else {
        return false;
    };
    items.iter().any(|entry| {
        entry.as_str().and_then(trim_non_empty).is_some_and(|tier| {
            FAST_SPEED_TIER_IDS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(tier))
        })
    })
}

fn descriptor_offers_fast(descriptor: &ParsedDescriptor) -> bool {
    if descriptor.is_boolean() && descriptor.id.eq_ignore_ascii_case(FAST_MODE_OPTION_ID) {
        return true;
    }
    if let ParsedDescriptorKind::Select { options, .. } = &descriptor.kind {
        if descriptor.is_speed_select() {
            return options.iter().any(|opt| {
                FAST_SERVICE_TIER_IDS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(&opt.id))
            });
        }
        if descriptor
            .id
            .eq_ignore_ascii_case(ADDITIONAL_SPEED_TIERS_OPTION_ID)
        {
            return options.iter().any(|opt| {
                FAST_SPEED_TIER_IDS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(&opt.id))
            });
        }
    }
    false
}

fn extract_effort_options(
    descriptors: &[ParsedDescriptor],
) -> (Vec<ModelEffortOption>, Option<String>) {
    let Some(reasoning) = descriptors.iter().find(|d| d.is_reasoning_select()) else {
        return (Vec::new(), None);
    };
    let ParsedDescriptorKind::Select {
        options,
        current_value,
        prompt_injected_values,
        ..
    } = &reasoning.kind
    else {
        return (Vec::new(), None);
    };
    let effort_options: Vec<ModelEffortOption> = options
        .iter()
        .filter(|choice| {
            let is_prompt_injected = prompt_injected_values.iter().any(|p| p == &choice.id);
            let is_legacy_persistent = reasoning
                .id
                .eq_ignore_ascii_case(REASONING_EFFORT_OPTION_ID)
                && choice.id.eq_ignore_ascii_case(PERSISTENT_VALUE);
            !is_prompt_injected && !is_legacy_persistent
        })
        .map(|choice| ModelEffortOption {
            id: choice.id.clone(),
            label: choice.label.clone(),
            is_default: choice.is_default,
        })
        .collect();
    if effort_options.is_empty() {
        return (Vec::new(), None);
    }
    let default_effort_id = current_value
        .as_deref()
        .and_then(|curr| {
            effort_options
                .iter()
                .find(|opt| opt.id.eq_ignore_ascii_case(curr))
                .map(|opt| opt.id.clone())
        })
        .or_else(|| {
            effort_options
                .iter()
                .find(|opt| opt.is_default)
                .map(|opt| opt.id.clone())
        });
    (effort_options, default_effort_id)
}

/// Project a normalized [`ModelCapabilitySummary`] from a JSON catalog model object
/// (`ServerProviderModel`) or a bare `ModelCapabilities` JSON object.
pub fn summarize_model_capabilities_json(
    model_json: &str,
) -> Result<ModelCapabilitySummary, ThreadControlError> {
    check_json_size(model_json, MAX_MODEL_SWITCH_JSON_BYTES)?;
    let Some(raw) = trim_non_empty(model_json) else {
        return Ok(ModelCapabilitySummary::default());
    };
    if raw == "null" {
        return Ok(ModelCapabilitySummary::default());
    }
    let parsed: Value = parse_json(raw, MODEL_CAPABILITIES_FIELD, MAX_MODEL_SWITCH_JSON_BYTES)?;
    let Some(root) = parsed.as_object() else {
        return Err(ThreadControlError::InvalidInput {
            field: MODEL_CAPABILITIES_FIELD.to_owned(),
            reason: "expected a catalog model or capabilities JSON object".to_owned(),
        });
    };
    let caps = root
        .get("capabilities")
        .and_then(Value::as_object)
        .unwrap_or(root);

    let descriptors_val = [
        caps.get("optionDescriptors"),
        root.get("optionDescriptors"),
        root.get("options"),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.is_null());
    let has_explicit_option_descriptors = descriptors_val.is_some();
    let descriptors = match descriptors_val {
        Some(list) => parse_descriptor_list(list)?,
        None => Vec::new(),
    };

    let input_modalities = caps.get("inputModalities").and_then(Value::as_object);
    let has_image = input_modalities
        .and_then(|m| m.get("image"))
        .and_then(Value::as_bool)
        == Some(true);
    let has_video = input_modalities
        .and_then(|m| m.get("video"))
        .and_then(Value::as_bool)
        == Some(true)
        || caps.get("videoInput").is_some_and(|v| !v.is_null());
    let has_audio = input_modalities
        .and_then(|m| m.get("audio"))
        .and_then(Value::as_bool)
        == Some(true)
        || caps.get("audioInput").is_some_and(|v| !v.is_null());
    let has_pdf = input_modalities
        .and_then(|m| m.get("pdf"))
        .and_then(Value::as_bool)
        == Some(true);
    let mut modalities = Vec::new();
    if has_image {
        modalities.push("image".to_owned());
    }
    if has_video {
        modalities.push("video".to_owned());
    }
    if has_audio {
        modalities.push("audio".to_owned());
    }
    if has_pdf {
        modalities.push("pdf".to_owned());
    }

    let (effort_options, default_effort_id) = extract_effort_options(&descriptors);
    let supports_reasoning_flag = caps
        .get("supportsReasoning")
        .and_then(Value::as_bool)
        .or_else(|| root.get("supportsReasoningEffort").and_then(Value::as_bool));
    let has_reasoning = supports_reasoning_flag == Some(true)
        || !effort_options.is_empty()
        || descriptors
            .iter()
            .any(ParsedDescriptor::is_reasoning_select)
        || descriptors
            .iter()
            .any(ParsedDescriptor::is_thinking_boolean);

    let has_fast = caps.get("supportsFastMode").and_then(Value::as_bool) == Some(true)
        || has_fast_speed_tier_value(root.get(ADDITIONAL_SPEED_TIERS_OPTION_ID))
        || has_fast_speed_tier_value(caps.get(ADDITIONAL_SPEED_TIERS_OPTION_ID))
        || descriptors.iter().any(descriptor_offers_fast);

    let has_web_search = caps.get("supportsWebSearch").and_then(Value::as_bool) == Some(true);
    let has_multi_agent = caps.get("supportsMultiAgent").and_then(Value::as_bool) == Some(true);
    let is_retiring = caps.get("retirementAt").is_some_and(|value| match value {
        Value::String(s) => trim_non_empty(s).is_some(),
        Value::Number(n) => {
            n.as_i64().is_some_and(|ts| ts > 0)
                || n.as_u64().is_some_and(|ts| ts > 0)
                || n.as_f64().is_some_and(|ts| ts.is_finite() && ts > 0.0)
        }
        _ => false,
    });
    let upgrade_target_slug = str_field(caps, "upgradeTargetSlug").map(str::to_owned);

    Ok(ModelCapabilitySummary {
        context_label: format_context_window_tokens(positive_u64_field(
            caps,
            "contextWindowTokens",
        )),
        max_output_label: format_context_window_tokens(positive_u64_field(caps, "maxOutputTokens")),
        modalities,
        has_image,
        has_video,
        has_audio,
        has_pdf,
        has_reasoning,
        has_fast,
        has_web_search,
        has_multi_agent,
        is_retiring,
        upgrade_target_slug,
        effort_options,
        default_effort_id,
        has_explicit_option_descriptors,
    })
}
