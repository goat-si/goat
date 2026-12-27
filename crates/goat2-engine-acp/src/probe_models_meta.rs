//! Per-model `_meta` and `providerSources` helpers for [super::models].

use std::collections::{BTreeMap, HashSet};

use goat2_contracts::{ProviderModelSource, ProviderOptionDescriptor};
use serde_json::Value;

use super::{
    MAX_ID_LENGTH, MAX_NAME_LENGTH, MAX_OPTION_CHOICES, MAX_TEXT_LENGTH,
    acp_provider_option_descriptors, flatten_select_choices,
};
use crate::probe::support::{bounded_opaque_value, bounded_text};

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn effort_display_label(value: &str) -> String {
    match value {
        "off" => "Off".to_owned(),
        "minimal" => "Minimal".to_owned(),
        "low" => "Low".to_owned(),
        "medium" => "Medium".to_owned(),
        "high" => "High".to_owned(),
        "xhigh" => "Extra High".to_owned(),
        "max" => "Max".to_owned(),
        "ultrabrowse" => "Ultrabrowse".to_owned(),
        other => other.to_owned(),
    }
}

fn speed_display_label(value: &str) -> String {
    match value {
        "standard" => "Standard".to_owned(),
        "fast" => "Fast".to_owned(),
        "ultrafast" => "Ultrafast".to_owned(),
        other => other.to_owned(),
    }
}

/// v1 `advertisedReasoningEffort` (probe.ts:79-108): the session's reasoning option with the levels
/// a model advertises in `_meta` (object array or string array).
pub fn advertised_reasoning_effort(
    option: Option<&Value>,
    meta: Option<&Value>,
) -> Option<Option<ProviderOptionDescriptor>> {
    let meta = meta.filter(|m| !m.is_null())?;
    if meta.get("supportsReasoningEffort") == Some(&Value::Bool(false)) {
        return Some(None);
    }
    let option = option.filter(|o| str_of(o, "type") == Some("select"))?;
    let levels = meta.get("reasoningEfforts")?.as_array()?;
    let existing_labels: BTreeMap<String, String> = flatten_select_choices(option)
        .into_iter()
        .map(|c| (c.value, c.name))
        .collect();
    let options: Vec<Value> = levels
        .iter()
        .filter_map(|level| {
            if let Some(value) = level.as_str() {
                let name = existing_labels
                    .get(value)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| effort_display_label(value));
                return Some(serde_json::json!({"value": value, "name": name}));
            }
            let value = level.get("value")?.as_str()?;
            let name = level
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    existing_labels
                        .get(value)
                        .filter(|s| !s.is_empty())
                        .cloned()
                })
                .unwrap_or_else(|| value.to_owned());
            Some(serde_json::json!({"value": value, "name": name}))
        })
        .collect();
    let current = meta
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .or_else(|| str_of(option, "currentValue"))
        .unwrap_or_default();
    let mut merged = option.clone();
    if let Some(object) = merged.as_object_mut() {
        object.insert("options".into(), Value::Array(options));
        object.insert("currentValue".into(), Value::String(current.to_owned()));
    }
    acp_provider_option_descriptors(&[merged], None)
        .into_iter()
        .next()
        .map(Some)
}

/// Per-model `serviceTier` speed descriptor from `_meta.speeds` (string or `{value, label}` array).
pub fn advertised_speed_option(
    option: Option<&Value>,
    meta: Option<&Value>,
) -> Option<ProviderOptionDescriptor> {
    let meta = meta.filter(|m| !m.is_null())?;
    let speeds = meta.get("speeds")?.as_array()?;
    if speeds.is_empty() {
        return None;
    }
    let existing_labels: BTreeMap<String, String> = option
        .map(flatten_select_choices)
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.value, c.name))
        .collect();
    let options: Vec<Value> = speeds
        .iter()
        .filter_map(|entry| {
            if let Some(value) = entry.as_str() {
                let name = existing_labels
                    .get(value)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| speed_display_label(value));
                return Some(serde_json::json!({"value": value, "name": name}));
            }
            let value = entry.get("value")?.as_str()?;
            let name = entry
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    existing_labels
                        .get(value)
                        .filter(|s| !s.is_empty())
                        .cloned()
                })
                .unwrap_or_else(|| speed_display_label(value));
            Some(serde_json::json!({"value": value, "name": name}))
        })
        .collect();
    if options.is_empty() {
        return None;
    }
    let current = meta
        .get("speed")
        .and_then(Value::as_str)
        .or_else(|| option.and_then(|o| str_of(o, "currentValue")))
        .unwrap_or("standard");
    let mut merged = option.cloned().unwrap_or_else(|| {
        serde_json::json!({
            "id": "serviceTier",
            "name": "Speed",
            "type": "select"
        })
    });
    if let Some(object) = merged.as_object_mut() {
        object.insert("id".into(), Value::String("serviceTier".to_owned()));
        object.insert("options".into(), Value::Array(options));
        object.insert("currentValue".into(), Value::String(current.to_owned()));
    }
    acp_provider_option_descriptors(&[merged], None)
        .into_iter()
        .next()
}

pub(super) fn parse_provider_sources(model_option: Option<&Value>) -> Vec<ProviderModelSource> {
    let Some(entries) = model_option
        .and_then(|o| o.get("_meta"))
        .and_then(|m| m.get("providerSources"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in entries {
        let Some(id) = str_of(entry, "id").and_then(|v| bounded_opaque_value(v, MAX_ID_LENGTH))
        else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let label = bounded_text(str_of(entry, "label").unwrap_or(&id), MAX_NAME_LENGTH);
        let status = str_of(entry, "status")
            .map(|s| bounded_text(s, MAX_TEXT_LENGTH))
            .filter(|s| !s.is_empty());
        let remaining_percent = entry
            .get("remainingPercent")
            .and_then(Value::as_u64)
            .and_then(|v| u8::try_from(v.min(100)).ok());
        let available = entry
            .get("available")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        out.push(ProviderModelSource {
            id,
            label: if label.is_empty() {
                "Default".to_owned()
            } else {
                label
            },
            status,
            remaining_percent,
            available,
        });
        if out.len() == MAX_OPTION_CHOICES {
            break;
        }
    }
    out
}
