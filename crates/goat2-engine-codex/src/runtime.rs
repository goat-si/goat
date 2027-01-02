//! Turn settings ported from GOAT v1 `apps/server/src/orchestration-v2/Adapters/
//! CodexTurnStartParams.ts` (goat origin/dev 916b5ccc): the runtime-mode table (:46-92) and the
//! per-turn fields built from the model selection (:107-127, :183-208).

use serde_json::{Value, json};

use crate::contract::{ModelSelection, ProviderOptionSelectionValue, RuntimeMode};

/// Approval policy, reviewer and sandbox policy a runtime mode sends with every turn.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeDefaults {
    pub approval_policy: Value,
    pub approvals_reviewer: &'static str,
    pub sandbox_policy: Value,
}

/// v1 `codexRuntimeModeTurnDefaults` (CodexTurnStartParams.ts:46-92).
pub fn runtime_defaults(mode: RuntimeMode) -> RuntimeDefaults {
    match mode {
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => RuntimeDefaults {
            approval_policy: json!("untrusted"),
            approvals_reviewer: "user",
            sandbox_policy: json!({ "type": "readOnly" }),
        },
        RuntimeMode::AutoAcceptEdits => RuntimeDefaults {
            approval_policy: json!("on-request"),
            approvals_reviewer: "user",
            sandbox_policy: json!({ "type": "workspaceWrite" }),
        },
        RuntimeMode::Auto => RuntimeDefaults {
            approval_policy: json!("on-request"),
            approvals_reviewer: "auto_review",
            sandbox_policy: json!({ "type": "workspaceWrite" }),
        },
        RuntimeMode::FullAccess => RuntimeDefaults {
            approval_policy: json!({
                "granular": {
                    "mcp_elicitations": true,
                    "request_permissions": false,
                    "rules": false,
                    "sandbox_approval": false,
                    "skill_approval": false,
                }
            }),
            approvals_reviewer: "user",
            sandbox_policy: json!({ "type": "dangerFullAccess" }),
        },
    }
}

/// The runtime policy is independent of the selected collaboration mode, as in v1.
pub fn turn_defaults(
    mode: RuntimeMode,
    _interaction: &goat2_contracts::ProviderInteractionMode,
) -> RuntimeDefaults {
    runtime_defaults(mode)
}

/// Append [runtime_defaults] after user overrides so the thread mode wins. The CLI rejects
/// `untrusted`, so use `on-request` with a read-only sandbox to require approval beyond reads.
pub fn terminal_overrides(mode: RuntimeMode) -> Vec<std::ffi::OsString> {
    let defaults = runtime_defaults(mode);
    let approval = match &defaults.approval_policy {
        Value::String(policy) if policy == "untrusted" => json!("on-request"),
        policy => policy.clone(),
    };
    let sandbox = match defaults.sandbox_policy["type"].as_str() {
        Some("workspaceWrite") => "workspace-write",
        Some("dangerFullAccess") => "danger-full-access",
        _ => "read-only",
    };
    [
        format!("approval_policy={}", toml_inline(&approval)),
        format!("approvals_reviewer=\"{}\"", defaults.approvals_reviewer),
        format!("sandbox_mode=\"{sandbox}\""),
    ]
    .into_iter()
    .flat_map(|setting| ["-c".into(), setting.into()])
    .collect()
}

/// A TOML inline value for the strings, booleans and tables of [runtime_defaults].
fn toml_inline(value: &Value) -> String {
    match value {
        Value::Object(table) => format!(
            "{{{}}}",
            table
                .iter()
                .map(|(key, value)| format!("{key}={}", toml_inline(value)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        // A JSON string of these plain words is also a TOML basic string.
        other => other.to_string(),
    }
}

/// v1 `getModelSelectionStringOptionValue` (packages/shared/src/model.ts:71).
pub fn string_option<'a>(selection: &'a ModelSelection, id: &str) -> Option<&'a str> {
    option(selection, id).and_then(|value| match value {
        ProviderOptionSelectionValue::Text(text) => Some(text.as_str()),
        ProviderOptionSelectionValue::Flag(_) => None,
    })
}

/// v1 `getModelSelectionBooleanOptionValue`.
pub fn bool_option(selection: &ModelSelection, id: &str) -> Option<bool> {
    option(selection, id).and_then(|value| match value {
        ProviderOptionSelectionValue::Flag(flag) => Some(*flag),
        ProviderOptionSelectionValue::Text(_) => None,
    })
}

fn option<'a>(selection: &'a ModelSelection, id: &str) -> Option<&'a ProviderOptionSelectionValue> {
    selection
        .options
        .as_ref()?
        .iter()
        .find(|option| option.id == id)
        .map(|option| &option.value)
}

/// v1 `codexModelFamily` (packages/shared/src/model.ts:387).
fn codex_model_family(slug: &str) -> &str {
    match slug.strip_prefix("openai.") {
        Some(rest) if rest.starts_with("gpt-") => rest,
        _ => slug,
    }
}

/// v1 `codexDefaultReasoningEffortOverride` (provider/CodexProvider.ts:170).
pub fn default_effort_override(model: &str) -> Option<&'static str> {
    (codex_model_family(model) == "gpt-6-astra").then_some("medium")
}

/// v1 CodexTurnStartParams.ts:107-111: the selected effort, else the model's override.
pub fn reasoning_effort(selection: &ModelSelection) -> Option<String> {
    let mode = selection.persistence_mode();
    if mode == Some(true) {
        return Some("persistent".into());
    }
    // Omitting effort can preserve the previous turn's setting. Older selections
    // may have stored the mode in place of the ordinary effort.
    string_option(selection, "reasoningEffort")
        .filter(|value| !value.is_empty() && *value != "persistent")
        .or_else(|| default_effort_override(&selection.model))
        .or_else(|| (mode == Some(false)).then_some("medium"))
        .map(str::to_owned)
}

/// v1 `getCodexServiceTierOptionValue` (apps/server/src/codexModelOptions.ts:7-13),
/// with explicit `"default"` wire pinning for guarded models so server defaults never escalate.
pub fn service_tier(selection: &ModelSelection) -> Option<String> {
    let raw = string_option(selection, "serviceTier")
        .map(str::to_string)
        .or_else(|| (bool_option(selection, "fastMode") == Some(true)).then(|| "fast".to_string()));
    goat2_engine_api::service_tier_policy::pinned_codex_service_tier(
        &selection.model,
        raw.as_deref(),
    )
}

/// Fail-closed validation rejecting disallowed service tiers for guarded models.
pub fn validate_model_selection(
    selection: &ModelSelection,
) -> Result<(), goat2_engine_api::service_tier_policy::ServiceTierPolicyError> {
    goat2_engine_api::service_tier_policy::validate_model_selection(selection)
}

/// v1 CodexTurnStartParams.ts:201-207: Codex keeps no per-thread choice, so every turn sends
/// the collaboration mode with the model and effort.
pub fn collaboration_mode(
    model: &str,
    effort: Option<&str>,
    mode: &goat2_contracts::ProviderInteractionMode,
) -> Value {
    let mut settings = json!({ "model": model });
    if let Some(effort) = effort {
        settings["reasoning_effort"] = json!(effort);
    }
    let mode = if matches!(mode, goat2_contracts::ProviderInteractionMode::Default) {
        "default"
    } else {
        "plan"
    };
    json!({ "mode": mode, "settings": settings })
}

#[cfg(test)]
mod forward_mode_tests {
    use super::*;

    #[test]
    fn collaboration_mode_can_select_plan() {
        use goat2_contracts::ProviderInteractionMode::{Default, Plan};
        for (mode, expected) in [(Default, "default"), (Plan, "plan"), (Default, "default")] {
            assert_eq!(
                collaboration_mode("test-model", None, &mode)["mode"],
                expected
            );
        }
    }

    #[test]
    fn future_runtime_mode_uses_approval_required_policy() {
        assert_eq!(
            runtime_defaults(RuntimeMode::Unknown("future".into())),
            runtime_defaults(RuntimeMode::ApprovalRequired),
        );
    }

    #[test]
    fn plan_and_default_use_the_same_runtime_policy() {
        for mode in [
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
            RuntimeMode::FullAccess,
            RuntimeMode::Unknown("future".into()),
        ] {
            let plan = turn_defaults(
                mode.clone(),
                &goat2_contracts::ProviderInteractionMode::Plan,
            );
            assert_eq!(
                plan,
                turn_defaults(
                    mode.clone(),
                    &goat2_contracts::ProviderInteractionMode::Default
                )
            );
            assert_eq!(plan, runtime_defaults(mode));
        }
    }
}
