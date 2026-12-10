//! How MCP tools name a child's provider and model, and the one alias between their spellings.
//!
//! `task.create` (and `thread.start`) take `target:{providerInstanceId, model, options}`;
//! `thread.launch` takes `modelSelection:{instanceId, model, options}` (v1 `ModelSelection`).
//! Agents copy one shape into the other tool, so each accepts the other's provider field as an
//! alias. Both spellings at once must name the same instance; different values are refused with
//! the correct shape in the message.

use goat2_contracts::{ModelSelection, ProviderInstanceId, ProviderOptionSelection};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ThreadStartMcpOptions;

/// The task.create target shape, as quoted in error messages and the tool guide.
pub const TASK_TARGET_EXAMPLE: &str = r#"target:{providerInstanceId:"codex", model:"gpt-6.1-terra", options:[{id:"reasoningEffort", value:"xhigh"}]}"#;
/// The thread.launch model shape, as quoted in error messages and the tool guide.
pub const LAUNCH_MODEL_EXAMPLE: &str = r#"modelSelection:{instanceId:"codex", model:"gpt-6.1-terra", options:[{id:"reasoningEffort", value:"xhigh"}]}"#;
/// The thread.set_model shape, as quoted in error messages and the tool guide.
pub const SET_MODEL_EXAMPLE: &str = r#"modelSelection:{instanceId?:"antigravity", model?:"gemini-4-neon", options?:[{id:"thought_level", value:"high"}]}"#;

/// Partial or full model selection patch for `thread.set_model`: accepts `instanceId` or
/// `providerInstanceId`, optional `model`, and optional `options` (array or key-value map).
/// At least one field must be present; omitted `instanceId`/`model` inherit the thread's current
/// selection on the owning host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadModelSelectionPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<ProviderInstanceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<ThreadStartMcpOptions>,
}

impl ThreadModelSelectionPatch {
    /// Merge this patch onto `current`, preserving the thread's current provider/model when
    /// omitted. When only `options` changes on the same provider and model, option ids in the
    /// patch override matching ids while preserving unrelated options; when provider or model
    /// changes, `options` replaces the previous options (or clears them when omitted).
    pub fn resolve_against(self, current: &ModelSelection) -> Result<ModelSelection, &'static str> {
        let next_instance = self
            .instance_id
            .filter(|id| !id.as_str().trim().is_empty())
            .unwrap_or_else(|| current.instance_id.clone());
        let next_model = match self.model {
            Some(model) => {
                let trimmed = model.trim();
                if trimmed.is_empty() {
                    return Err("modelSelection.model must not be empty");
                }
                trimmed.to_owned()
            }
            None => {
                if current.model.trim().is_empty() {
                    return Err(
                        "modelSelection.model is required when the thread has no model set",
                    );
                }
                current.model.clone()
            }
        };
        let same_target = next_instance == current.instance_id && next_model == current.model;
        let patch_options = self.options.map(|opts| match opts {
            ThreadStartMcpOptions::List(list) => list,
            ThreadStartMcpOptions::Map(map) => map
                .into_iter()
                .map(|(id, value)| ProviderOptionSelection { id, value })
                .collect(),
        });
        let options = match (same_target, patch_options) {
            (true, Some(updates)) => {
                let mut merged = current.options.clone().unwrap_or_default();
                for opt in updates {
                    if let Some(existing) = merged.iter_mut().find(|e| e.id == opt.id) {
                        existing.value = opt.value;
                    } else {
                        merged.push(opt);
                    }
                }
                (!merged.is_empty()).then_some(merged)
            }
            (true, None) => current.options.clone(),
            (false, Some(updates)) => (!updates.is_empty()).then_some(updates),
            (false, None) => None,
        };
        Ok(ModelSelection {
            instance_id: next_instance,
            model: next_model,
            options,
        })
    }
}

impl<'de> Deserialize<'de> for ThreadModelSelectionPatch {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            #[serde(default)]
            instance_id: Option<String>,
            #[serde(default)]
            provider_instance_id: Option<String>,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            options: Option<ThreadStartMcpOptions>,
        }
        let wire = Wire::deserialize(d).map_err(|e| {
            de::Error::custom(format!(
                "invalid thread.set_model modelSelection: {e}. thread.set_model takes {SET_MODEL_EXAMPLE}"
            ))
        })?;
        let instance = one_instance(wire.instance_id, wire.provider_instance_id).ok_or_else(|| {
            de::Error::custom(format!(
                "thread.set_model modelSelection.instanceId and modelSelection.providerInstanceId name different provider instances; send only instanceId, e.g. {SET_MODEL_EXAMPLE}"
            ))
        })?;
        if instance.is_none() && wire.model.is_none() && wire.options.is_none() {
            return Err(de::Error::custom(format!(
                "thread.set_model modelSelection needs at least one of instanceId, model, or options, e.g. {SET_MODEL_EXAMPLE}"
            )));
        }
        if let Some(model) = &wire.model
            && model.trim().is_empty()
        {
            return Err(de::Error::custom(
                "thread.set_model modelSelection.model must not be empty",
            ));
        }
        if let Some(inst) = &instance
            && inst.trim().is_empty()
        {
            return Err(de::Error::custom(
                "thread.set_model modelSelection.instanceId must not be empty",
            ));
        }
        Ok(Self {
            instance_id: instance.map(|id| ProviderInstanceId::new(id.trim())),
            model: wire.model.map(|m| m.trim().to_owned()),
            options: wire.options,
        })
    }
}

/// Target for `task.create`, extending `ThreadStartMcpTarget` with an optional Pen 2 `host`.
/// `instanceId` is read as an alias of `providerInstanceId` and written back as
/// `providerInstanceId`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreateTarget {
    pub host: Option<String>,
    pub provider_instance_id: Option<String>,
    pub model: Option<String>,
    pub options: Option<ThreadStartMcpOptions>,
}

impl<'de> Deserialize<'de> for TaskCreateTarget {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            #[serde(default)]
            host: Option<String>,
            #[serde(default)]
            provider_instance_id: Option<String>,
            #[serde(default)]
            instance_id: Option<String>,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            options: Option<ThreadStartMcpOptions>,
        }
        let wire = Wire::deserialize(d).map_err(|e| {
            de::Error::custom(format!(
                "invalid task.create target: {e}. task.create takes {TASK_TARGET_EXAMPLE}, plus target.host for a Pen 2 peer"
            ))
        })?;
        let provider_instance_id = one_instance(wire.provider_instance_id, wire.instance_id)
            .ok_or_else(|| {
                de::Error::custom(format!(
                    "task.create target.providerInstanceId and target.instanceId name different provider instances; send only providerInstanceId, e.g. {TASK_TARGET_EXAMPLE}"
                ))
            })?;
        Ok(Self {
            host: wire.host,
            provider_instance_id,
            model: wire.model,
            options: wire.options,
        })
    }
}

/// thread.launch modelSelection: v1 ModelSelection (unknown keys ignored, as before), with
/// providerInstanceId read as an alias of instanceId.
pub(super) fn read_launch_model_selection<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<ModelSelection>, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Wire {
        #[serde(default)]
        instance_id: Option<String>,
        #[serde(default)]
        provider_instance_id: Option<String>,
        model: String,
        #[serde(default)]
        options: Option<Vec<ProviderOptionSelection>>,
    }
    let wire = Option::<Wire>::deserialize(d).map_err(|e| {
        de::Error::custom(format!(
            "invalid thread.launch modelSelection: {e}. thread.launch takes {LAUNCH_MODEL_EXAMPLE}"
        ))
    })?;
    let Some(wire) = wire else {
        return Ok(None);
    };
    let instance = one_instance(wire.instance_id, wire.provider_instance_id).ok_or_else(|| {
        de::Error::custom(format!(
            "thread.launch modelSelection.instanceId and modelSelection.providerInstanceId name different provider instances; send only instanceId, e.g. {LAUNCH_MODEL_EXAMPLE}"
        ))
    })?;
    let Some(instance) = instance else {
        return Err(de::Error::custom(format!(
            "thread.launch modelSelection needs instanceId, e.g. {LAUNCH_MODEL_EXAMPLE}"
        )));
    };
    Ok(Some(ModelSelection {
        instance_id: ProviderInstanceId::new(instance),
        model: wire.model,
        options: wire.options,
    }))
}

/// One instance from both spellings; None when both are present and not byte-equal (a padded
/// value is never merged with an unpadded one, so what is selected is what was compared).
fn one_instance(canonical: Option<String>, alias: Option<String>) -> Option<Option<String>> {
    match (canonical, alias) {
        (Some(a), Some(b)) if a != b => None,
        (Some(a), _) => Some(Some(a)),
        (None, b) => Some(b),
    }
}

/// A hint appended to a decode error so the agent sees the right shape: the other tool's
/// top-level key (modelSelection on task.create/thread.start, target on thread.launch), or two
/// different provider instances in a thread.start target, whose contract error is opaque.
/// Never echoes argument values.
pub fn model_shape_hint(path: &str, args: &Value) -> Option<String> {
    let target = args.get("target");
    let field = |key: &str| target.and_then(|t| t.get(key)).and_then(Value::as_str);
    match path {
        "task.create" | "thread.start" if args.get("modelSelection").is_some() => Some(format!(
            "{path} has no modelSelection; it takes {TASK_TARGET_EXAMPLE}"
        )),
        "thread.start"
            if field("providerInstanceId")
                .zip(field("instanceId"))
                .is_some_and(|(a, b)| a != b) =>
        {
            Some(format!(
                "thread.start target.providerInstanceId and target.instanceId name different provider instances; send only providerInstanceId, e.g. {TASK_TARGET_EXAMPLE}"
            ))
        }
        "thread.launch" if args.get("target").is_some() => Some(format!(
            "thread.launch has no target; it takes {LAUNCH_MODEL_EXAMPLE}"
        )),
        "thread.set_model" if args.get("target").is_some() => Some(format!(
            "thread.set_model has no target; it takes {SET_MODEL_EXAMPLE}"
        )),
        _ => None,
    }
}

/// A decode error message with [model_shape_hint] appended when one applies.
pub fn with_model_shape_hint(path: &str, args: &Value, message: String) -> String {
    match model_shape_hint(path, args) {
        Some(hint) => format!("{message}. {hint}"),
        None => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(v: Value) -> Result<TaskCreateTarget, String> {
        serde_json::from_value(v).map_err(|e| e.to_string())
    }

    #[test]
    fn task_target_reads_instance_id_as_provider_instance_id() {
        let alias = target(json!({"instanceId":"codex","model":"gpt-6.1-terra",
            "options":[{"id":"reasoningEffort","value":"xhigh"}]}))
        .unwrap();
        let canonical = target(json!({"providerInstanceId":"codex","model":"gpt-6.1-terra",
            "options":[{"id":"reasoningEffort","value":"xhigh"}]}))
        .unwrap();
        assert_eq!(alias, canonical);
        assert_eq!(alias.provider_instance_id.as_deref(), Some("codex"));
        // Written back in the canonical spelling.
        let out = serde_json::to_value(&alias).unwrap();
        assert_eq!(out["providerInstanceId"], "codex");
        assert!(out.get("instanceId").is_none());
        // Both spellings with the same value are one instance.
        let both = target(json!({"providerInstanceId":"codex","instanceId":"codex"})).unwrap();
        assert_eq!(both.provider_instance_id.as_deref(), Some("codex"));
        // Padding is not equality: what is compared is what is selected.
        let padded = target(json!({"providerInstanceId":" codex ","instanceId":"codex"}));
        assert!(
            padded
                .unwrap_err()
                .contains("name different provider instances")
        );
    }

    #[test]
    fn task_target_refuses_two_different_instances_and_names_the_shape() {
        let err =
            target(json!({"providerInstanceId":"codex","instanceId":"claudeAgent"})).unwrap_err();
        assert!(err.contains("name different provider instances"), "{err}");
        assert!(err.contains(TASK_TARGET_EXAMPLE), "{err}");
        let err = target(json!({"provider":"codex"})).unwrap_err();
        assert!(err.contains("unknown field `provider`"), "{err}");
        assert!(err.contains(TASK_TARGET_EXAMPLE), "{err}");
    }

    fn launch(v: Value) -> Result<Option<ModelSelection>, String> {
        read_launch_model_selection(v).map_err(|e| e.to_string())
    }

    #[test]
    fn launch_model_reads_provider_instance_id_as_instance_id() {
        let alias = launch(json!({"providerInstanceId":"codex","model":"gpt-6.1-terra",
            "options":[{"id":"reasoningEffort","value":"xhigh"}]}))
        .unwrap()
        .unwrap();
        let canonical = launch(json!({"instanceId":"codex","model":"gpt-6.1-terra",
            "options":[{"id":"reasoningEffort","value":"xhigh"}]}))
        .unwrap()
        .unwrap();
        assert_eq!(alias, canonical);
        assert_eq!(alias.instance_id.as_str(), "codex");
        assert_eq!(launch(Value::Null).unwrap(), None);
        // Wired into thread.launch's arguments.
        let args: crate::ThreadLaunchArgs = serde_json::from_value(json!({"title":"t",
            "modelSelection":{"providerInstanceId":"codex","model":"gpt-6.1-terra"}}))
        .unwrap();
        assert_eq!(args.model_selection.unwrap().instance_id.as_str(), "codex");
        let args: crate::ThreadLaunchArgs = serde_json::from_value(json!({"title":"t"})).unwrap();
        assert_eq!(args.model_selection, None);
        let args = json!({"title":"t","modelSelection":{"model":"m"}});
        assert!(serde_json::from_value::<crate::ThreadLaunchArgs>(args).is_err());
    }

    #[test]
    fn launch_model_refuses_conflicts_and_a_missing_instance() {
        let err =
            launch(json!({"instanceId":"codex","providerInstanceId":"claudeAgent","model":"m"}))
                .unwrap_err();
        assert!(err.contains("name different provider instances"), "{err}");
        assert!(err.contains(LAUNCH_MODEL_EXAMPLE), "{err}");
        let err = launch(json!({"model":"m"})).unwrap_err();
        assert!(err.contains("needs instanceId"), "{err}");
        let err = launch(json!({"instanceId":"codex"})).unwrap_err();
        assert!(err.contains("missing field `model`"), "{err}");
        assert!(err.contains(LAUNCH_MODEL_EXAMPLE), "{err}");
    }

    #[test]
    fn the_other_tools_key_gets_a_shape_hint() {
        let hint = model_shape_hint("task.create", &json!({"modelSelection":{}})).unwrap();
        assert!(hint.contains(TASK_TARGET_EXAMPLE), "{hint}");
        let hint = model_shape_hint("thread.launch", &json!({"target":{}})).unwrap();
        assert!(hint.contains(LAUNCH_MODEL_EXAMPLE), "{hint}");
        assert_eq!(model_shape_hint("task.create", &json!({"target":{}})), None);
        let conflict = json!({"target":{"providerInstanceId":"codex","instanceId":"claudeAgent"}});
        let hint = model_shape_hint("thread.start", &conflict).unwrap();
        assert!(hint.contains("name different provider instances"), "{hint}");
        assert!(!hint.contains("claudeAgent"), "{hint}");
        let same = json!({"target":{"providerInstanceId":"codex","instanceId":"codex"}});
        assert_eq!(model_shape_hint("thread.start", &same), None);
    }

    #[test]
    fn set_model_patch_resolves_effort_only_model_change_and_rejects_conflicts() {
        let current = ModelSelection {
            instance_id: ProviderInstanceId::new("antigravity"),
            model: "gemini-4-neon".into(),
            options: Some(vec![
                ProviderOptionSelection {
                    id: "thought_level".into(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Text("xhigh".into()),
                },
                ProviderOptionSelection {
                    id: "fastMode".into(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Flag(true),
                },
            ]),
        };
        let effort_only: ThreadModelSelectionPatch =
            serde_json::from_value(json!({"options": {"thought_level": "high"}})).unwrap();
        let merged = effort_only.resolve_against(&current).unwrap();
        assert_eq!(merged.instance_id.as_str(), "antigravity");
        assert_eq!(merged.model, "gemini-4-neon");
        assert_eq!(
            merged.options.as_ref().unwrap().len(),
            2,
            "unrelated option preserved"
        );
        assert_eq!(
            merged
                .options
                .as_ref()
                .unwrap()
                .iter()
                .find(|o| o.id == "thought_level")
                .unwrap()
                .value,
            goat2_contracts::ProviderOptionSelectionValue::Text("high".into())
        );

        let model_switch: ThreadModelSelectionPatch = serde_json::from_value(json!({
            "providerInstanceId": "antigravity",
            "model": "gemini-4-carbon",
            "options": [{"id": "thought_level", "value": "medium"}]
        }))
        .unwrap();
        let switched = model_switch.resolve_against(&current).unwrap();
        assert_eq!(switched.model, "gemini-4-carbon");
        assert_eq!(switched.options.as_ref().unwrap().len(), 1);

        assert!(serde_json::from_value::<ThreadModelSelectionPatch>(json!({})).is_err());
        assert!(
            serde_json::from_value::<ThreadModelSelectionPatch>(json!({
                "instanceId": "codex",
                "providerInstanceId": "antigravity"
            }))
            .is_err()
        );
    }
}
