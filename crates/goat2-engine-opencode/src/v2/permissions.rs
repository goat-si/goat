//! Permission rule ordering for OpenCode 2 sessions.

use std::path::{Component, Path, PathBuf};

use goat2_contracts::{RequestOutcome, RuntimeMode};
use serde_json::{Value, json};

use crate::common::runtime_mode::known_runtime_mode;
use crate::common::screen_approval::is_non_cacheable_goat_approval;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rule {
    pub action: String,
    pub resource: String,
    pub effect: String,
}

pub(super) struct PermissionRequest<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub action: &'a str,
    pub save: &'a [String],
}

fn rule(action: &str, effect: &str) -> Rule {
    Rule {
        action: action.into(),
        resource: "*".into(),
        effect: effect.into(),
    }
}

/// Allow rules for the extra folders the person gave a thread: each folder and what is in it. A folder that a
/// pattern could widen (relative, a whole drive, with ".." or a wildcard in its name) gets no rule, so OpenCode asks.
#[allow(
    dead_code,
    reason = "the session start parameters do not carry the folders yet"
)]
pub(super) fn external_directory_rules(additional_workspace_roots: &[PathBuf]) -> Vec<Rule> {
    let mut rules: Vec<Rule> = Vec::new();
    for root in additional_workspace_roots {
        let Some(root) = scoped_root(root) else {
            continue;
        };
        for resource in [root.clone(), format!("{root}/**")] {
            let rule = Rule {
                action: "external_directory".into(),
                resource,
                effect: "allow".into(),
            };
            if !rules.contains(&rule) {
                rules.push(rule);
            }
        }
    }
    rules
}

fn scoped_root(root: &Path) -> Option<String> {
    let plain = root.is_absolute()
        && root.parent().is_some()
        && !root.components().any(|part| part == Component::ParentDir);
    // Collecting the components drops a trailing separator.
    let root: PathBuf = root.components().collect();
    root.to_str()
        .filter(|root| plain && !root.contains(['*', '?']))
        .map(|root| root.replace(std::path::MAIN_SEPARATOR, "/"))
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
                if matches!(mode, RuntimeMode::AutoAcceptEdits | RuntimeMode::Auto) {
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

/// Port of `apps/engine-helper/src/engines/opencode2/permissions.ts:37-59`.
fn non_cacheable(action: &str) -> bool {
    let lower = action.trim().to_lowercase();
    is_non_cacheable_goat_approval(&[action], None)
        || ["goat_screen_run", "goat_call", "goat_run", "goat_code_run"]
            .iter()
            .any(|name| {
                ["_", ".", "/"]
                    .iter()
                    .any(|separator| lower.ends_with(&format!("{separator}{name}")))
            })
}

/// Port of `apps/engine-helper/src/engines/opencode2/permissions.ts:119-130`.
/// Persistent grants are local to this session; the server is always answered once.
pub(super) fn permission_reply(
    request: &PermissionRequest<'_>,
    outcome: &RequestOutcome,
    grants: &[Rule],
    no_cache: bool,
) -> Result<(Value, Vec<Rule>), &'static str> {
    let approved = matches!(
        outcome,
        RequestOutcome::Accept | RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways
    );
    if !approved && !matches!(outcome, RequestOutcome::Decline | RequestOutcome::Cancel) {
        return Err("OpenCode permission requires an approval decision");
    }
    let mut next = grants.to_vec();
    if matches!(
        outcome,
        RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways
    ) && !no_cache
        && !non_cacheable(request.action)
    {
        for resource in request.save {
            if !next
                .iter()
                .any(|entry| entry.action == request.action && entry.resource == *resource)
            {
                next.push(Rule {
                    action: request.action.into(),
                    resource: resource.clone(),
                    effect: "allow".into(),
                });
            }
        }
    }
    let mut reply = json!({"sessionID":request.session_id,"requestID":request.id,"decision":if approved {"once"} else {"reject"}});
    if matches!(outcome, RequestOutcome::Decline) {
        reply["message"] = json!("The user declined this request.");
    }
    Ok((reply, next))
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
