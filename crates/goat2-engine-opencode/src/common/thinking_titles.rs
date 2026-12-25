//! The beta header for thinking titles in the configuration GOAT passes to OpenCode.
//!
//! OpenCode sends `thinking.display: "titles"` as configured, and the provider refuses it without the
//! beta. OpenCode 1 reads headers on a model (`provider`). OpenCode 2 reads them on a provider, a
//! model, a variant and an agent's request (`providers`, `agents`). OpenCode adds its own beta names
//! to the header by itself. A configuration file OpenCode reads on its own is not seen here.

use goat2_engine_api::{
    ANTHROPIC_BETA_HEADER, asks_for_thinking_titles, with_thinking_titles_beta,
};
use serde_json::{Map, Value};

/// `content` with the beta wherever titles are asked for. Everything else stays byte for byte,
/// content that is no JSON object included.
pub(crate) fn with_beta(content: String) -> String {
    if !content.contains("titles") {
        return content;
    }
    let Ok(mut config) = serde_json::from_str::<Value>(&content) else {
        return content;
    };
    let mut changed = false;
    for provider in entries(&mut config, "provider") {
        for model in entries(provider, "models") {
            let asks = model.get("options").is_some_and(asks_for_thinking_titles)
                || model
                    .get("variants")
                    .and_then(Value::as_object)
                    .is_some_and(|variants| variants.values().any(asks_for_thinking_titles));
            changed |= asks && set_beta(model, None);
        }
    }
    for provider in entries(&mut config, "providers") {
        let provider_asks = asks(provider);
        changed |= provider_asks && set_beta(provider, None);
        let provider_beta = beta_of(provider);
        for model in entries(provider, "models") {
            // A model without a header of its own keeps its provider's.
            let model_asks = asks(model) || (provider_asks && beta_of(model).is_some());
            changed |= model_asks && set_beta(model, provider_beta.as_deref());
            let model_beta = beta_of(model).or_else(|| provider_beta.clone());
            for variant in model
                .get_mut("variants")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                let inherits = (model_asks || provider_asks) && beta_of(variant).is_some();
                changed |= (asks(variant) || inherits) && set_beta(variant, model_beta.as_deref());
            }
        }
    }
    for agent in entries(&mut config, "agents") {
        if let Some(request) = agent.get_mut("request") {
            changed |= asks(request) && set_beta(request, None);
        }
    }
    if changed { config.to_string() } else { content }
}

fn entries<'a>(object: &'a mut Value, key: &str) -> impl Iterator<Item = &'a mut Value> {
    object
        .get_mut(key)
        .and_then(Value::as_object_mut)
        .into_iter()
        .flat_map(Map::values_mut)
}

/// OpenCode 2 keeps request options in `settings` or `body`.
fn asks(object: &Value) -> bool {
    ["settings", "body"]
        .into_iter()
        .filter_map(|key| object.get(key))
        .any(asks_for_thinking_titles)
}

fn beta_of(object: &Value) -> Option<String> {
    object
        .get("headers")?
        .as_object()?
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(ANTHROPIC_BETA_HEADER))?
        .1
        .as_str()
        .map(str::to_owned)
}

/// Adds the beta to the object's own header, or to a new one that starts from `inherited` (which the
/// new one replaces). False when nothing changed.
fn set_beta(object: &mut Value, inherited: Option<&str>) -> bool {
    let own = beta_of(object);
    let beta = with_thinking_titles_beta(own.as_deref().or(inherited));
    if own.as_ref() == Some(&beta) {
        return false;
    }
    let Some(headers) = object
        .as_object_mut()
        .map(|object| {
            object
                .entry("headers")
                .or_insert_with(|| Value::Object(Map::new()))
        })
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let name = headers
        .keys()
        .find(|name| name.eq_ignore_ascii_case(ANTHROPIC_BETA_HEADER))
        .cloned()
        .unwrap_or_else(|| ANTHROPIC_BETA_HEADER.to_owned());
    headers.insert(name, beta.into());
    true
}
