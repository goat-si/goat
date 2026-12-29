//! The model inventory of the OpenCode 2 probe (`apps/engine-helper/src/engines/opencode2/probe.ts`
//! :74-110 `readModels`, `providerNames`, `fingerprint`, `activating` and :198-211
//! `projectModels`, after GOAT v1 `status.ts` :145-210, :366-380, :385-503, :647-675).

use std::collections::HashMap;

use goat2_contracts::{
    ModelCapabilities, ModelInputModalities, ServerProviderModel, limits::MAX_SAFE_WIRE_INTEGER,
};
use regex::Regex;
use serde_json::{Value, json};

use super::super::{collate::locale_compare, sdk_call::CallError};

/// One validated `GET /api/model` entry.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CatalogModel {
    pub provider_id: String,
    pub id: String,
    pub name: String,
    pub variants: Vec<String>,
    pub family: Option<String>,
    pub released: f64,
    pub deprecated: bool,
    /// `input/output` of the base (untiered) cost.
    pub price: Option<String>,
    pub context_window_tokens: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub supports_reasoning: Option<bool>,
    pub input_modalities: Option<ModelInputModalities>,
}

/// Provider id to display name.
pub(super) type Names = HashMap<String, String>;

fn nonempty(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

fn finite(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
}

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

/// A number as JavaScript's `String(n)` prints the common cases (integers without a fraction).
fn js_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

fn model(entry: &Value) -> Option<CatalogModel> {
    if !entry.is_object() {
        return None;
    }
    let provider_id = nonempty(entry.get("providerID"))?;
    let id = nonempty(entry.get("id"))?;
    let name = nonempty(entry.get("name"))?;
    let variants = entry
        .get("variants")?
        .as_array()?
        .iter()
        .map(|variant| {
            variant
                .is_object()
                .then(|| nonempty(variant.get("id")).map(str::to_owned))
                .flatten()
        })
        .collect::<Option<Vec<_>>>()?;
    let released = finite(
        entry
            .get("time")
            .filter(|time| time.is_object())?
            .get("released"),
    )?;
    let costs = entry.get("cost")?.as_array()?;
    let mut price = None;
    for cost in costs {
        if !cost.is_object() {
            return None;
        }
        let input = finite(cost.get("input"))?;
        let output = finite(cost.get("output"))?;
        if price.is_none() && cost.get("tier").is_none() {
            price = Some(format!("{}/{}", js_number(input), js_number(output)));
        }
    }
    let status = entry.get("status")?.as_str()?;
    if !["active", "alpha", "beta", "deprecated"].contains(&status) {
        return None;
    }
    let family = match entry.get("family") {
        None => None,
        Some(Value::String(family)) => Some(family.clone()),
        Some(_) => return None,
    };
    let limit = entry.get("limit").filter(|value| value.is_object());
    let context_window_tokens =
        positive_safe_token_count(limit.and_then(|limit| limit.get("context")));
    let max_output_tokens = positive_safe_token_count(limit.and_then(|limit| limit.get("output")));
    let raw_caps = entry.get("capabilities").filter(|value| value.is_object());
    let supports_reasoning = raw_caps
        .and_then(|caps| caps.get("reasoning"))
        .and_then(Value::as_bool);
    let input_modalities = input_modalities(raw_caps);
    Some(CatalogModel {
        provider_id: provider_id.to_owned(),
        id: id.to_owned(),
        name: name.to_owned(),
        variants,
        family,
        released,
        deprecated: status == "deprecated",
        price,
        context_window_tokens,
        max_output_tokens,
        supports_reasoning,
        input_modalities,
    })
}

/// probe.ts:78-94 `readModels`: every entry must be valid, or the whole catalog is.
pub(super) fn read_models(value: &Value) -> Option<Vec<CatalogModel>> {
    value.get("data")?.as_array()?.iter().map(model).collect()
}

/// probe.ts:96-99 `providerNames`.
pub(super) fn provider_names(value: &Value) -> Option<Names> {
    value
        .get("data")?
        .as_array()?
        .iter()
        .map(|provider| {
            if !provider.is_object() {
                return None;
            }
            let id = nonempty(provider.get("id"))?;
            let name = provider.get("name")?.as_str()?;
            Some((id.to_owned(), name.to_owned()))
        })
        .collect()
}

/// probe.ts:101-105: equal for two reads of the same non-empty catalog.
pub(super) fn fingerprint(models: &[CatalogModel], names: &Names) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = models
        .iter()
        .map(|model| {
            let mut variants = model.variants.clone();
            variants.sort();
            json!([
                model.provider_id,
                model.id,
                model.name,
                names.get(&model.provider_id),
                variants
            ])
            .to_string()
        })
        .collect();
    lines.sort();
    Some(lines.join("\n"))
}

/// probe.ts:106-110: OpenCode is still activating its plugins (a declared
/// `ServiceUnavailableError` for service `plugin`).
pub(super) fn activating(error: &CallError) -> bool {
    error.declared().is_some_and(|body| {
        let named =
            |key: &str| body.get(key).and_then(Value::as_str) == Some("ServiceUnavailableError");
        (named("name") || named("_tag"))
            && body.get("service").and_then(Value::as_str) == Some("plugin")
    })
}

/// probe.ts:200: the id without version digits (sizes like `8b` stay).
fn release_line(id: &str) -> String {
    static PATTERNS: std::sync::OnceLock<(Option<Regex>, Option<Regex>)> =
        std::sync::OnceLock::new();
    let (size, digits) = PATTERNS.get_or_init(|| {
        (
            Regex::new(r"^\d+(\.\d+)?[bm]$").ok(),
            Regex::new(r"[\d.]+").ok(),
        )
    });
    id.to_lowercase()
        .split(['-', '_'])
        .map(|token| {
            if size.as_ref().is_some_and(|size| size.is_match(token)) {
                token.to_owned()
            } else {
                digits.as_ref().map_or_else(
                    || token.to_owned(),
                    |digits| digits.replace_all(token, "").into_owned(),
                )
            }
        })
        .collect()
}

fn model_capabilities(entry: &CatalogModel) -> Option<ModelCapabilities> {
    let mut caps =
        crate::v1::variant_capabilities(&entry.provider_id, &entry.variants).unwrap_or_default();
    caps.context_window_tokens = entry.context_window_tokens;
    caps.max_output_tokens = entry.max_output_tokens;
    caps.input_modalities = entry.input_modalities.clone();
    if let Some(reasoning) = entry.supports_reasoning {
        caps.supports_reasoning = Some(reasoning);
    }
    (caps != ModelCapabilities::default()).then_some(caps)
}

/// probe.ts:199-211 `projectModels`: `provider/model` slugs sorted by name; a provider label unless
/// it is OpenCode's own; deprecated or superseded entries are legacy.
pub(super) fn project_models(catalog: &[CatalogModel], names: &Names) -> Vec<ServerProviderModel> {
    let mut projected: Vec<(String, ServerProviderModel)> = catalog
        .iter()
        .map(|entry| {
            let label = names
                .get(&entry.provider_id)
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .unwrap_or(&entry.provider_id);
            let superseded = entry.family.as_deref().is_some_and(|family| {
                !family.is_empty()
                    && catalog.iter().any(|other| {
                        other.provider_id == entry.provider_id
                            && other.family.as_deref() == Some(family)
                            && !other.deprecated
                            && other.released > entry.released
                            && (release_line(&other.id) == release_line(&entry.id)
                                || (entry.price.is_some() && other.price == entry.price))
                    })
            });
            let model = ServerProviderModel {
                slug: format!("{}/{}", entry.provider_id, entry.id),
                name: entry.name.clone(),
                short_name: None,
                sub_provider: (label.to_lowercase() != "opencode").then(|| label.to_owned()),
                aliases: None,
                badge: None,
                is_custom: false,
                is_default: None,
                is_legacy: (entry.deprecated || superseded).then_some(true),
                supports_text_generation: None,
                capabilities: model_capabilities(entry),
            };
            (entry.name.clone(), model)
        })
        .collect();
    projected.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    projected.into_iter().map(|(_, model)| model).collect()
}

#[cfg(test)]
#[path = "inventory_tests.rs"]
mod tests;
