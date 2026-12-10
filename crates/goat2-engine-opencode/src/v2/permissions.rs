//! Permission rule ordering for OpenCode 2 sessions.

use goat2_contracts::RuntimeMode;

use crate::common::runtime_mode::known_runtime_mode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rule {
    pub action: String,
    pub resource: String,
    pub effect: String,
}

fn rule(action: &str, effect: &str) -> Rule {
    Rule {
        action: action.into(),
        resource: "*".into(),
        effect: effect.into(),
    }
}

/// Port of `apps/engine-helper/src/engines/opencode2/permissions.ts:10-16`.
pub(super) fn permission_kind(action: &str, tool: Option<&str>) -> &'static str {
    let action = action.to_lowercase();
    let tool = tool.unwrap_or("").to_lowercase();
    let writes = ["edit", "write", "patch", "apply_patch"];
    if writes.contains(&action.as_str()) || writes.contains(&tool.as_str()) {
        return "file-change";
    }
    if ["read", "glob", "grep", "lsp", "external_directory"].contains(&action.as_str())
        || tool == "read"
        || ["glob", "grep", "search"]
            .iter()
            .any(|part| tool.contains(part))
    {
        return "file-read";
    }
    "command"
}

/// Port of `apps/engine-helper/src/engines/opencode2/permissions.ts:61-112`.
/// The server applies the last matching rule, so the order here is security-sensitive.
pub(super) fn session_rules(
    mode: &RuntimeMode,
    plan: bool,
    paths: &[Rule],
    grants: &[Rule],
    names: Option<(&str, Option<&str>)>,
    subagents_off: bool,
) -> Vec<Rule> {
    let mode = known_runtime_mode(mode);
    let mut rules = if mode == RuntimeMode::FullAccess {
        vec![rule("*", "allow")]
    } else {
        vec![
            rule("shell", "ask"),
            rule(
                "edit",
                if mode == RuntimeMode::AutoAcceptEdits {
                    "allow"
                } else {
                    "ask"
                },
            ),
            rule("external_directory", "ask"),
        ]
    };
    rules.extend_from_slice(grants);
    if plan {
        rules.push(rule("edit", "deny"));
    }
    rules.extend_from_slice(paths);
    match names {
        None => rules.push(rule("cua-driver-*", "deny")),
        Some((goat, cua)) => {
            rules.push(rule("t3-code-*", "deny"));
            rules.push(rule("goat-*", "deny"));
            let full = mode == RuntimeMode::FullAccess && !plan;
            rules.push(rule(
                &format!("{goat}_*"),
                if full { "allow" } else { "ask" },
            ));
            if plan {
                rules.push(rule(&format!("{goat}_goat_screen_run"), "deny"));
            }
            if !full {
                rules.push(rule(&format!("{goat}_goat_describe"), "allow"));
            }
            if !plan && (mode == RuntimeMode::Auto || mode == RuntimeMode::AutoAcceptEdits) {
                rules.push(rule(&format!("{goat}_goat_run"), "allow"));
                rules.push(rule(&format!("{goat}_goat_code_run"), "allow"));
            }
            rules.push(rule("cua-driver-*", "deny"));
            if let (false, Some(cua)) = (plan, cua) {
                rules.push(rule(
                    &format!("{cua}_*"),
                    if full { "allow" } else { "ask" },
                ));
            }
        }
    }
    if subagents_off {
        rules.push(rule("subagent", "deny"));
    }
    rules
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
