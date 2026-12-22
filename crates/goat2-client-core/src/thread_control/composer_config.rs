//! Composer config compared by [super::ModelSwitchGuard]: the model selection plus the runtime and
//! interaction mode, read from every shape the host and the apps already hold.

use goat2_contracts::ModelSelection;
use serde_json::{Map, Value};

use super::model_switch::model_selections_match;
use super::{MAX_MODEL_SWITCH_JSON_BYTES, ThreadControlError, check_json_size, trim_non_empty};

const MODEL_SELECTION_KEY: &str = "modelSelection";
const RUNTIME_MODE_KEY: &str = "runtimeMode";
const INTERACTION_MODE_KEY: &str = "interactionMode";
/// Every EngineConfig has it, and no other shape does.
const ENGINE_CONFIG_KEY: &str = "cwd";
const DEFAULT_INTERACTION_MODE: &str = "default";

/// A mode of None was not reported. It matches any mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComposerConfig {
    pub(crate) selection: ModelSelection,
    pub(crate) runtime_mode: Option<String>,
    pub(crate) interaction_mode: Option<String>,
}

impl ComposerConfig {
    /// Reads one of these shapes:
    /// - a ModelSelection, optionally with runtimeMode and interactionMode beside its fields
    /// - ThreadCard.engine or change_thread params: modelSelection, runtimeMode, interactionMode
    /// - only modes (a thread.changed line), which keeps the selection of known
    pub(crate) fn parse(
        raw: &str,
        field: &str,
        known: Option<&Self>,
    ) -> Result<Self, ThreadControlError> {
        check_json_size(raw, MAX_MODEL_SWITCH_JSON_BYTES)?;
        let invalid_json = |err: serde_json::Error| ThreadControlError::InvalidJson {
            field: field.to_owned(),
            reason: err.to_string(),
        };
        let invalid_input = |reason: &str| ThreadControlError::InvalidInput {
            field: field.to_owned(),
            reason: reason.to_owned(),
        };
        let mut value: Value = serde_json::from_str(raw).map_err(invalid_json)?;
        let (runtime_mode, interaction_mode) = match value.as_object() {
            Some(obj) => (
                read_mode(obj, RUNTIME_MODE_KEY, normalize_runtime_mode),
                // A card leaves the interaction mode out until it is first changed.
                read_mode(obj, INTERACTION_MODE_KEY, normalize_interaction_mode).or_else(|| {
                    obj.contains_key(ENGINE_CONFIG_KEY)
                        .then(|| DEFAULT_INTERACTION_MODE.to_owned())
                }),
            ),
            None => (None, None),
        };
        let nested = value
            .get_mut(MODEL_SELECTION_KEY)
            .map(Value::take)
            .filter(|nested| !nested.is_null());
        let names_model = value.get("instanceId").is_some() || value.get("model").is_some();
        let only_modes = nested.is_none()
            && !names_model
            && (runtime_mode.is_some() || interaction_mode.is_some());
        let selection = if only_modes {
            known
                .map(|config| config.selection.clone())
                .ok_or_else(|| invalid_input("names no model and none is known for this thread"))?
        } else {
            serde_json::from_value(nested.unwrap_or(value)).map_err(invalid_json)?
        };
        if trim_non_empty(selection.instance_id.as_str()).is_none() {
            return Err(invalid_input("instanceId must be non-empty"));
        }
        if trim_non_empty(&selection.model).is_none() {
            return Err(invalid_input("model must be non-empty"));
        }
        Ok(Self {
            selection,
            runtime_mode,
            interaction_mode,
        })
    }

    /// Fills the modes this config did not report from other.
    pub(crate) fn with_modes_from(mut self, other: Option<&Self>) -> Self {
        if let Some(other) = other {
            self.runtime_mode = self.runtime_mode.or_else(|| other.runtime_mode.clone());
            self.interaction_mode = self
                .interaction_mode
                .or_else(|| other.interaction_mode.clone());
        }
        self
    }

    pub(crate) fn matches(&self, other: &Self) -> bool {
        model_selections_match(&self.selection, &other.selection)
            && modes_match(&self.runtime_mode, &other.runtime_mode)
            && modes_match(&self.interaction_mode, &other.interaction_mode)
    }

    /// True while self is a card the host published halfway through the switch from baseline to
    /// target: the modes are written before the model or provider
    /// (LiveGoatCoreClientComposerConfig.swift matchesPendingWrite).
    pub(crate) fn is_partial_commit(&self, baseline: &Self, target: &Self) -> bool {
        let target_changes_model = target.selection.model != baseline.selection.model
            || target.selection.instance_id != baseline.selection.instance_id;
        target_changes_model
            && model_selections_match(&self.selection, &baseline.selection)
            && (modes_match(&self.runtime_mode, &baseline.runtime_mode)
                || modes_match(&self.runtime_mode, &target.runtime_mode))
            && (modes_match(&self.interaction_mode, &baseline.interaction_mode)
                || modes_match(&self.interaction_mode, &target.interaction_mode))
    }

    pub(crate) fn selection_json(&self) -> Result<String, ThreadControlError> {
        serde_json::to_string(&self.selection).map_err(|err| ThreadControlError::InvalidJson {
            field: "model_selection".to_owned(),
            reason: err.to_string(),
        })
    }
}

fn modes_match(left: &Option<String>, right: &Option<String>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left == right,
        _ => true,
    }
}

fn read_mode(obj: &Map<String, Value>, key: &str, normalize: fn(&str) -> String) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .and_then(trim_non_empty)
        .map(normalize)
}

/// Wire value of a runtime mode given as its wire value or as a picker label
/// (ComposerRuntimeMode in ComposerOptionSelection.kt). Unknown modes of newer hosts stay as sent.
fn normalize_runtime_mode(raw: &str) -> String {
    let wire = match raw.to_lowercase().replace([' ', '_'], "-").as_str() {
        "full-access" | "전체-권한" => "full-access",
        "auto" | "자동" => "auto",
        "auto-accept-edits" | "편집-자동-승인" => "auto-accept-edits",
        "approval-required" | "supervised" | "감독-모드" => "approval-required",
        _ => raw,
    };
    wire.to_owned()
}

/// The phones label the default interaction mode Code.
fn normalize_interaction_mode(raw: &str) -> String {
    let wire = match raw.to_lowercase().as_str() {
        "default" | "code" => DEFAULT_INTERACTION_MODE,
        "plan" => "plan",
        _ => raw,
    };
    wire.to_owned()
}
