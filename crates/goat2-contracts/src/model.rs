//! Model selection, lifted from GOAT v1 (`packages/contracts/src/modelSelection.ts`, `model.ts`,
//! `providerPolicy.ts` at goat-si/goat origin/dev 916b5ccc). Wire shape only: v1's decoder also
//! accepts a legacy `provider` key and an options object, which GOAT 2 never wrote.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ProviderInstanceId;

/// v1 `ProviderOptionSelectionValue`: a trimmed string or a boolean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ProviderOptionSelectionValue {
    Text(String),
    Flag(bool),
}

/// v1 `ProviderOptionSelection`, e.g. `{id: "reasoningEffort", value: "xhigh"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOptionSelection {
    pub id: String,
    pub value: ProviderOptionSelectionValue,
}

/// v1 `ModelSelection`: provider instance, model and model options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub instance_id: ProviderInstanceId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub options: Option<Vec<ProviderOptionSelection>>,
}

crate::open_enum! {
    /// v1 `RuntimeMode` (`providerPolicy.ts`).
    pub enum RuntimeMode => RuntimeModeKnown {
    ApprovalRequired => "approval-required",
    AutoAcceptEdits => "auto-accept-edits",
    Auto => "auto",
    FullAccess => "full-access",
    }
}

crate::open_enum! {
    /// Provider interaction policy; unknown persisted values are retained for newer hosts.
    pub enum ProviderInteractionMode => ProviderInteractionModeKnown {
    Default => "default",
    Plan => "plan",
    }
}

/// Per-thread override, separate from the ordinary reasoning choice restored on disable.
pub const PERSISTENCE_MODE_OPTION: &str = "persistenceMode";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersistenceControlAction {
    Pause,
    Resume,
}

impl ProviderOptionSelection {
    pub fn is_persistence_option(&self) -> bool {
        self.id == PERSISTENCE_MODE_OPTION
            || (self.id == "reasoningEffort"
                && matches!(&self.value, ProviderOptionSelectionValue::Text(value) if value == "persistent"))
    }
}

impl ModelSelection {
    /// Explicit false also fences the next start from adopting an existing turn.
    pub fn persistence_mode(&self) -> Option<bool> {
        let options = self.options.as_deref()?;
        if let Some(option) = options.iter().find(|o| o.id == PERSISTENCE_MODE_OPTION) {
            return match option.value {
                ProviderOptionSelectionValue::Flag(value) => Some(value),
                ProviderOptionSelectionValue::Text(_) => None,
            };
        }
        options
            .iter()
            .any(ProviderOptionSelection::is_persistence_option)
            .then_some(true)
    }

    pub fn without_persistence(&self) -> Self {
        let mut selection = self.clone();
        if let Some(options) = &mut selection.options {
            options.retain(|option| !option.is_persistence_option());
        }
        selection
    }
}
