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
        let resolved = ModelSelection {
            instance_id: next_instance,
            model: next_model,
            options,
        };
        if goat2_engine_api::service_tier_policy::validate_model_selection(&resolved).is_err() {
            return Err(
                "The selected model does not allow priority, fast, or ultrafast service tiers (service_tier_policy_denied).",
            );
        }
        Ok(resolved)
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
    /// The provider, when the machine that runs the task shall choose the account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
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
            driver: Option<String>,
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
        if provider_instance_id.is_some() && wire.driver.is_some() {
            return Err(de::Error::custom(format!(
                "task.create target takes providerInstanceId or driver, not both, e.g. {TASK_TARGET_EXAMPLE}"
            )));
        }
        if let (Some(model), Some(opts)) = (wire.model.as_deref(), wire.options.as_ref()) {
            let list: Vec<ProviderOptionSelection> = match opts {
                ThreadStartMcpOptions::List(list) => list.clone(),
                ThreadStartMcpOptions::Map(map) => map
                    .iter()
                    .map(|(id, value)| ProviderOptionSelection {
                        id: id.clone(),
                        value: value.clone(),
                    })
                    .collect(),
            };
            if let Err(err) =
                goat2_engine_api::service_tier_policy::validate_model_options(model, &list)
            {
                return Err(de::Error::custom(err.to_string()));
            }
        }
        Ok(Self {
            host: wire.host,
            provider_instance_id,
            driver: wire.driver,
            model: wire.model,
            options: wire.options,
        })
    }
}

/// thread.launch `modelSelection`: an account with its model, or no account and then the provider (driver), the
/// model or both, so the machine that runs the thread chooses the account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchModelSelection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<ProviderInstanceId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ProviderOptionSelection>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
}

impl From<ModelSelection> for LaunchModelSelection {
    fn from(selection: ModelSelection) -> Self {
        Self {
            instance_id: Some(selection.instance_id),
            model: Some(selection.model),
            options: selection.options,
            driver: None,
        }
    }
}

/// thread.launch modelSelection (unknown keys ignored, as in v1), with providerInstanceId read as an alias of
/// instanceId.
pub(super) fn read_launch_model_selection<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<LaunchModelSelection>, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Wire {
        #[serde(default)]
        instance_id: Option<String>,
        #[serde(default)]
        provider_instance_id: Option<String>,
        #[serde(default)]
        driver: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(
            default,
            deserialize_with = "super::mcp_call_args::read_launch_options"
        )]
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
    let refuse = |why: &str| {
        Err(de::Error::custom(format!(
            "thread.launch modelSelection {why}, e.g. {LAUNCH_MODEL_EXAMPLE}"
        )))
    };
    let blank = |text: &Option<String>| text.as_deref().is_some_and(|t| t.trim().is_empty());
    if blank(&wire.driver) || blank(&wire.model) {
        return refuse("has an empty driver or model");
    }
    match (&instance, &wire.driver, &wire.model) {
        (Some(_), Some(_), _) => return refuse("takes instanceId or driver, not both"),
        (Some(_), None, None) => return refuse("with an instanceId is missing field `model`"),
        (None, None, None) => return refuse("needs instanceId, driver or model"),
        _ => {}
    }
    if let (Some(model), Some(opts)) = (wire.model.as_deref(), wire.options.as_deref())
        && let Err(err) = goat2_engine_api::service_tier_policy::validate_model_options(model, opts)
    {
        return Err(de::Error::custom(err.to_string()));
    }
    Ok(Some(LaunchModelSelection {
        instance_id: instance.map(ProviderInstanceId::new),
        model: wire.model,
        options: wire.options,
        driver: wire.driver,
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

    fn launch(v: Value) -> Result<Option<LaunchModelSelection>, String> {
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
        assert_eq!(alias.instance_id.unwrap().as_str(), "codex");
        assert_eq!(launch(Value::Null).unwrap(), None);
        // Wired into thread.launch's arguments.
        let args: crate::ThreadLaunchArgs = serde_json::from_value(json!({"title":"t",
            "modelSelection":{"providerInstanceId":"codex","model":"gpt-6.1-terra"}}))
        .unwrap();
        let named = args.model_selection.unwrap().instance_id;
        assert_eq!(named.unwrap().as_str(), "codex");
        let args: crate::ThreadLaunchArgs = serde_json::from_value(json!({"title":"t"})).unwrap();
        assert_eq!(args.model_selection, None);
        let args = json!({"title":"t","modelSelection":{}});
        assert!(serde_json::from_value::<crate::ThreadLaunchArgs>(args).is_err());
    }

    #[test]
    fn launch_model_refuses_conflicts_and_a_missing_instance() {
        let err =
            launch(json!({"instanceId":"codex","providerInstanceId":"claudeAgent","model":"m"}))
                .unwrap_err();
        assert!(err.contains("name different provider instances"), "{err}");
        assert!(err.contains(LAUNCH_MODEL_EXAMPLE), "{err}");
        let err = launch(json!({"options":[]})).unwrap_err();
        assert!(err.contains("needs instanceId, driver or model"), "{err}");
        let err = launch(json!({"instanceId":"codex","driver":"codex","model":"m"})).unwrap_err();
        assert!(err.contains("not both"), "{err}");
        let err = launch(json!({"instanceId":"codex"})).unwrap_err();
        assert!(err.contains("missing field `model`"), "{err}");
        assert!(err.contains(LAUNCH_MODEL_EXAMPLE), "{err}");
    }

    #[test]
    fn a_launch_or_task_may_leave_the_account_to_the_machine_that_runs_it() {
        let by_model = launch(json!({"model":"m"})).unwrap().unwrap();
        assert_eq!((by_model.instance_id, by_model.driver), (None, None));
        let by_driver = launch(json!({"driver":"claudeAgent"})).unwrap().unwrap();
        assert_eq!(by_driver.driver.as_deref(), Some("claudeAgent"));
        assert_eq!(by_driver.model, None);
        let task: TaskCreateTarget =
            serde_json::from_value(json!({"driver":"claudeAgent"})).unwrap();
        assert_eq!(task.driver.as_deref(), Some("claudeAgent"));
        let both = json!({"driver":"codex","providerInstanceId":"codex"});
        assert!(serde_json::from_value::<TaskCreateTarget>(both).is_err());
        // A named account reads and writes as before, so receipts of earlier launches still match.
        let named = json!({"instanceId":"codex","model":"m"});
        assert_eq!(json!(launch(named.clone()).unwrap().unwrap()), named);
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

    #[test]
    fn mcp_targets_reject_disallowed_service_tier_for_guarded_model_fail_closed() {
        for bad in [
            json!({"providerInstanceId": "codex", "model": "openai/GPT-6.3-Astra", "options": [{"id": "serviceTier", "value": "priority"}]}),
            json!({"providerInstanceId": "codex", "model": "gpt-6.3-astra", "options": {"fastMode": true}}),
        ] {
            assert!(serde_json::from_value::<TaskCreateTarget>(bad).is_err());
        }
        assert!(
            launch(json!({
                "instanceId": "aside", "model": "openai-codex/gpt-6.3-astra",
                "options": [{"id": "speed", "value": "ultrafast"}]
            }))
            .is_err()
        );
        let current = ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-6.3-astra".into(),
            options: None,
        };
        let patch: ThreadModelSelectionPatch =
            serde_json::from_value(json!({"options": {"serviceTier": "fast"}})).unwrap();
        assert!(patch.resolve_against(&current).is_err());
    }
}
