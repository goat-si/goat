//! Model selection for the OpenCode 2 API.

use std::collections::HashSet;

use goat2_contracts::{ModelSelection, ProviderOptionSelectionValue};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ModelRef {
    #[serde(rename = "providerID")]
    pub provider_id: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

/// Port of `apps/engine-helper/src/engines/opencode2/modelRef.ts:8-20`.
pub(super) fn model_ref(
    selection: &ModelSelection,
    listed: Option<&HashSet<String>>,
) -> Option<ModelRef> {
    let (provider, id) = selection.model.trim().split_once('/')?;
    if provider.is_empty() || id.is_empty() {
        return None;
    }
    let variant = selection
        .options
        .as_ref()
        .and_then(|options| options.iter().find(|option| option.id == "variant"))
        .and_then(|option| match &option.value {
            ProviderOptionSelectionValue::Text(value) if value != "goat:default" => {
                Some(value.clone())
            }
            _ => None,
        })
        .filter(|variant| listed.is_none_or(|variants| variants.contains(variant)));
    Some(ModelRef {
        provider_id: provider.to_owned(),
        id: id.to_owned(),
        variant,
    })
}

/// Port of `apps/engine-helper/src/engines/opencode2/modelRef.ts:23-24`.
pub(super) fn same_model(left: &ModelRef, right: Option<&ModelRef>) -> bool {
    right.is_some_and(|right| {
        left.provider_id == right.provider_id
            && left.id == right.id
            && left.variant.as_deref().unwrap_or("default")
                == right.variant.as_deref().unwrap_or("default")
    })
}

#[cfg(test)]
#[path = "model_ref_tests.rs"]
mod tests;
