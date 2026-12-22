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

/// Runtime and interaction mode. None was not reported or not chosen, and matches any mode.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Modes {
    pub(crate) runtime: Option<String>,
    pub(crate) interaction: Option<String>,
}

impl Modes {
    /// These modes, with the missing ones taken from other.
    pub(crate) fn or(self, other: &Self) -> Self {
        Self {
            runtime: self.runtime.or_else(|| other.runtime.clone()),
            interaction: self.interaction.or_else(|| other.interaction.clone()),
        }
    }

    fn pairs<'a>(&'a self, other: &'a Self) -> [(Option<&'a String>, Option<&'a String>); 2] {
        [
            (self.runtime.as_ref(), other.runtime.as_ref()),
            (self.interaction.as_ref(), other.interaction.as_ref()),
        ]
    }

    fn matches(&self, other: &Self) -> bool {
        self.pairs(other)
            .into_iter()
            .all(|(left, right)| left.is_none() || right.is_none() || left == right)
    }
}

/// What one switch request or one host snapshot names. The rest stays as it is on the host.
#[derive(Debug, Clone)]
pub(crate) struct ConfigPatch {
    pub(crate) selection: Option<ModelSelection>,
    pub(crate) modes: Modes,
}

impl ConfigPatch {
    /// Reads one of these shapes:
    /// - a ModelSelection, optionally with runtimeMode and interactionMode beside its fields
    /// - ThreadCard.engine or change_thread params: modelSelection, runtimeMode, interactionMode
    /// - only modes, as in a thread.changed line
    pub(crate) fn parse(raw: &str, field: &str) -> Result<Self, ThreadControlError> {
        check_json_size(raw, MAX_MODEL_SWITCH_JSON_BYTES)?;
        let invalid_json = |err: serde_json::Error| ThreadControlError::InvalidJson {
            field: field.to_owned(),
            reason: err.to_string(),
        };
        let mut value: Value = serde_json::from_str(raw).map_err(invalid_json)?;
        let modes = value
            .as_object()
            .map(|obj| Modes {
                runtime: read_mode(obj, RUNTIME_MODE_KEY, normalize_runtime_mode),
                // A card leaves the interaction mode out until it is first changed.
                interaction: read_mode(obj, INTERACTION_MODE_KEY, normalize_interaction_mode)
                    .or_else(|| {
                        obj.contains_key(ENGINE_CONFIG_KEY)
                            .then(|| DEFAULT_INTERACTION_MODE.to_owned())
                    }),
            })
            .unwrap_or_default();
        let nested = value
            .get_mut(MODEL_SELECTION_KEY)
            .map(Value::take)
            .filter(|nested| !nested.is_null());
        let names_model = value.get("instanceId").is_some() || value.get("model").is_some();
        if nested.is_none() && !names_model && modes != Modes::default() {
            return Ok(Self {
                selection: None,
                modes,
            });
        }
        let selection: ModelSelection =
            serde_json::from_value(nested.unwrap_or(value)).map_err(invalid_json)?;
        for (part, name) in [
            (selection.instance_id.as_str(), "instanceId"),
            (selection.model.as_str(), "model"),
        ] {
            if trim_non_empty(part).is_none() {
                return Err(ThreadControlError::InvalidInput {
                    field: field.to_owned(),
                    reason: format!("{name} must be non-empty"),
                });
            }
        }
        Ok(Self {
            selection: Some(selection),
            modes,
        })
    }

    /// This patch, with the parts it does not name taken from other.
    pub(crate) fn or(self, other: &Self) -> Self {
        Self {
            selection: self.selection.or_else(|| other.selection.clone()),
            modes: self.modes.or(&other.modes),
        }
    }

    /// Full config on the known selection. Modes that are not named stay None.
    pub(crate) fn on(
        self,
        known: Option<&ModelSelection>,
        field: &str,
    ) -> Result<ComposerConfig, ThreadControlError> {
        let selection = self.selection.or_else(|| known.cloned()).ok_or_else(|| {
            ThreadControlError::InvalidInput {
                field: field.to_owned(),
                reason: "names no model and none is known for this thread".to_owned(),
            }
        })?;
        Ok(ComposerConfig {
            selection,
            modes: self.modes,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComposerConfig {
    pub(crate) selection: ModelSelection,
    pub(crate) modes: Modes,
}

impl ComposerConfig {
    pub(crate) fn with_modes_from(mut self, other: Option<&Self>) -> Self {
        if let Some(other) = other {
            self.modes = self.modes.or(&other.modes);
        }
        self
    }

    pub(crate) fn matches(&self, other: &Self) -> bool {
        model_selections_match(&self.selection, &other.selection)
            && self.modes.matches(&other.modes)
    }

    /// True when self reports everything target asks for.
    pub(crate) fn satisfies(&self, target: &Self) -> bool {
        model_selections_match(&self.selection, &target.selection)
            && self
                .modes
                .pairs(&target.modes)
                .into_iter()
                .all(|(own, wanted)| wanted.is_none() || own == wanted)
    }

    /// True when this card shows target although previous, the config known before it, did not.
    pub(crate) fn newly_shows(&self, target: &Self, previous: &Self) -> bool {
        self.matches(target)
            && (!self.matches(previous) || (self.satisfies(target) && !previous.satisfies(target)))
    }

    /// True while self is a card the host published halfway through the switch from baseline to
    /// target: the modes are written before the model or provider
    /// (LiveGoatCoreClientComposerConfig.swift matchesPendingWrite).
    pub(crate) fn is_partial_commit(&self, baseline: &Self, target: &Self) -> bool {
        let target_changes_model = target.selection.model != baseline.selection.model
            || target.selection.instance_id != baseline.selection.instance_id;
        let modes_agree = self
            .modes
            .pairs(&baseline.modes)
            .into_iter()
            .zip(self.modes.pairs(&target.modes))
            .all(|((own, before), (_, after))| {
                own.is_none()
                    || before.is_none()
                    || after.is_none()
                    || own == before
                    || own == after
            });
        target_changes_model
            && model_selections_match(&self.selection, &baseline.selection)
            && modes_agree
    }

    pub(crate) fn selection_json(&self) -> Result<String, ThreadControlError> {
        serde_json::to_string(&self.selection).map_err(|err| ThreadControlError::InvalidJson {
            field: "model_selection".to_owned(),
            reason: err.to_string(),
        })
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
