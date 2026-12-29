//! apps/engine-helper/src/catalog.ts catalog mapping.
use goat2_contracts::{ModelInputModalities, limits::MAX_SAFE_WIRE_INTEGER};
use goat2_engine_sdk::catalog::{ProbeCatalog, ProbeCatalogUpdate, ProviderSlashCommand};
use serde_json::Value;

/// apps/engine-helper/src/catalog.ts:36: preserve successful lists or report the catalog error.
pub(crate) fn probe_catalog_fields(catalog: Result<ProbeCatalog, String>) -> ProbeCatalogUpdate {
    match catalog {
        Ok(catalog) => ProbeCatalogUpdate::Listed(catalog),
        Err(error) => ProbeCatalogUpdate::Failed(error),
    }
}
/// apps/engine-helper/src/catalog.ts:43: built-in compact command.
pub(crate) fn compact_slash_command() -> ProviderSlashCommand {
    ProviderSlashCommand {
        name: "compact".into(),
        description: Some("Summarize the conversation and reduce context usage".into()),
        input: None,
    }
}
/// apps/engine-helper/src/catalog.ts:49: trim optional values.
pub(crate) fn trim_optional(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

pub(crate) fn positive_safe_token_count(value: Option<&Value>) -> Option<u64> {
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

pub(crate) fn input_modalities(capabilities: Option<&Value>) -> Option<ModelInputModalities> {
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
