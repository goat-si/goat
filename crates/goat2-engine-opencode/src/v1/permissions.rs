//! Permission rulesets for OpenCode 1.x sessions and their native child sessions.
//!
//! Port of `apps/engine-helper/src/engines/opencode/permissions.ts` (itself adapted from v1
//! `permissionRules.ts`). Rules stay in OpenCode's wire shape (`{permission, pattern, action}`); session
//! metadata keeps GOAT's installed base (`goatPermissionBase`), earlier bases
//! (`goatPreviousPermissionBases`) and whether GOAT owns the trailing subagent deny
//! (`goatSubagentDeny`).

use goat2_contracts::RuntimeMode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::common::runtime_mode::known_runtime_mode;

/// One OpenCode permission rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Rule {
    pub permission: String,
    pub pattern: String,
    pub action: String,
}

impl Rule {
    fn new(permission: &str, pattern: &str, action: &str) -> Self {
        Self {
            permission: permission.to_owned(),
            pattern: pattern.to_owned(),
            action: action.to_owned(),
        }
    }
}

/// The trailing rule GOAT appends when native subagents are off (`nativeSubagentLimit === 0`).
pub(super) fn subagent_deny() -> Rule {
    Rule::new("task", "*", "deny")
}

/// A native ruleset from the server (`permission ?? []`). A ruleset that does not parse is an
/// error: dropping an unreadable rule could drop a deny.
pub(super) fn parse_rules(value: Option<&Value>) -> Result<Vec<Rule>, ()> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone()).map_err(|_| ()),
    }
}

/// The JSON array of `rules`.
pub(super) fn rules_json(rules: &[Rule]) -> Value {
    serde_json::to_value(rules).unwrap_or_else(|_| json!([]))
}

/// Port of `permissions.ts:6-25` (`permissionRules`): GOAT's base for a runtime mode. Unknown
/// modes fall back to approval-required.
pub(super) fn permission_rules(requested: &RuntimeMode) -> Vec<Rule> {
    let mode = known_runtime_mode(requested);
    if mode == RuntimeMode::FullAccess {
        return vec![
            Rule::new("*", "*", "allow"),
            Rule::new("external_directory", "*", "allow"),
        ];
    }
    let restricted = [
        "bash",
        "edit",
        "webfetch",
        "websearch",
        "codesearch",
        "external_directory",
        "doom_loop",
    ];
    let allowed = [
        "question",
        "read",
        "glob",
        "grep",
        "lsp",
        "todowrite",
        "task",
        "skill",
    ];
    let mut rules = vec![Rule::new("*", "*", "deny")];
    rules.extend(restricted.iter().map(|p| Rule::new(p, "*", "deny")));
    rules.push(Rule::new("*", "*", "ask"));
    rules.extend(restricted.iter().map(|p| Rule::new(p, "*", "ask")));
    rules.extend(allowed.iter().map(|p| Rule::new(p, "*", "allow")));
    rules.push(Rule::new("read", "*.env", "ask"));
    rules.push(Rule::new("read", "*.env.*", "ask"));
    rules.push(Rule::new("read", "*.env.example", "allow"));
    if mode == RuntimeMode::AutoAcceptEdits {
        rules.push(Rule::new("edit", "*", "allow"));
    }
    rules
}

/// Port of `permissions.ts:28-31` (`ownsSubagentDeny`).
pub(super) fn owns_subagent_deny(native: &[Rule], metadata: Option<&Map<String, Value>>) -> bool {
    metadata.and_then(|m| m.get("goatSubagentDeny")) == Some(&Value::Bool(true))
        && native.last() == Some(&subagent_deny())
}

fn starts_with(rules: &[Rule], prefix: &[Rule], offset: usize) -> bool {
    prefix
        .iter()
        .enumerate()
        .all(|(index, rule)| rules.get(offset + index) == Some(rule))
}

fn inherited_only(rules: &[Rule]) -> Vec<Rule> {
    rules
        .iter()
        .filter(|rule| rule.permission == "external_directory" || rule.action == "deny")
        .cloned()
        .collect()
}

/// Port of `permissions.ts:32-49` (`childPermissionRules`): a child gets the parent's current base,
/// keeps its own deny and ask rules (never broadens with child allows), drops blocks it inherited
/// from earlier parent bases, and ends with GOAT's subagent deny when subagents are off.
pub(super) fn child_permission_rules(
    mode: &RuntimeMode,
    native: &[Rule],
    previous_parents: &[Vec<Rule>],
    subagents_denied: bool,
    metadata: Option<&Map<String, Value>>,
) -> Vec<Rule> {
    let parent = permission_rules(mode);
    let native = if owns_subagent_deny(native, metadata) {
        &native[..native.len() - 1]
    } else {
        native
    };
    let inherited = inherited_only(&parent);
    let mut sources: Vec<Vec<Rule>> = previous_parents.to_vec();
    sources.extend(parent_permission_bases(&[], metadata));
    sources.push(parent.clone());
    let mut blocks: Vec<Vec<Rule>> = sources
        .iter()
        .flat_map(|rules| [rules.clone(), inherited_only(rules)])
        .filter(|rules| !rules.is_empty())
        .collect();
    blocks.sort_by_key(|rules| std::cmp::Reverse(rules.len()));
    let mut local = Vec::new();
    let mut offset = 0;
    while offset < native.len() {
        if let Some(block) = blocks
            .iter()
            .find(|rules| starts_with(native, rules, offset))
        {
            offset += block.len();
        } else {
            local.push(native[offset].clone());
            offset += 1;
        }
    }
    let mut rules = parent;
    rules.extend(local.into_iter().filter(|rule| {
        (rule.action == "deny" || rule.action == "ask") && !inherited.contains(rule)
    }));
    if subagents_denied {
        rules.push(subagent_deny());
    }
    rules
}

/// Port of `permissions.ts:56-59` (`parseBase`): a non-empty array of well-formed rules.
fn parse_base(value: &Value) -> Option<Vec<Rule>> {
    let items = value.as_array().filter(|items| !items.is_empty())?;
    items
        .iter()
        .map(|item| {
            let object = item.as_object()?;
            let permission = object.get("permission")?.as_str()?;
            let pattern = object.get("pattern")?.as_str()?;
            let action = object.get("action")?.as_str()?;
            matches!(action, "allow" | "ask" | "deny")
                .then(|| Rule::new(permission, pattern, action))
        })
        .collect()
}

fn array_field<'a>(metadata: Option<&'a Map<String, Value>>, key: &str) -> &'a [Value] {
    metadata
        .and_then(|m| m.get(key))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Port of `permissions.ts:61-65` (`parentPermissionBases`): the last 16 recorded bases (previous,
/// history, current) that parse, then the native ruleset when it is not empty.
pub(super) fn parent_permission_bases(
    native: &[Rule],
    metadata: Option<&Map<String, Value>>,
) -> Vec<Vec<Rule>> {
    let current = metadata
        .and_then(|m| m.get("goatPermissionBase"))
        .cloned()
        .unwrap_or(Value::Null);
    let mut recorded: Vec<Value> = array_field(metadata, "goatPreviousPermissionBases").to_vec();
    recorded.extend_from_slice(array_field(metadata, "goatPermissionBaseHistory"));
    recorded.push(current);
    let start = recorded.len().saturating_sub(16);
    let mut bases: Vec<Vec<Rule>> = recorded[start..].iter().filter_map(parse_base).collect();
    if !native.is_empty() {
        bases.push(native.to_vec());
    }
    bases
}

/// What [resume_permission_rules] decided for a resumed root session.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ResumePolicy {
    pub permission: Vec<Rule>,
    pub metadata: Map<String, Value>,
    pub dropped_unverified_allows: bool,
}

/// Port of `permissions.ts:67-92` (`resumePermissionRules`): replace GOAT's recorded base with the
/// current one while keeping native rules after it and the metadata. With no recorded or known
/// base, a legacy `*` prefix keeps only deny and ask rules and reports dropped allows.
pub(super) fn resume_permission_rules(
    mode: &RuntimeMode,
    native: &[Rule],
    metadata: Option<&Map<String, Value>>,
) -> ResumePolicy {
    let base = permission_rules(mode);
    let mut previous: Vec<Vec<Rule>> = array_field(metadata, "goatPreviousPermissionBases")
        .iter()
        .filter_map(parse_base)
        .collect();
    let current = metadata
        .and_then(|m| m.get("goatPermissionBase"))
        .and_then(parse_base);
    let mut candidates: Vec<Vec<Rule>> = previous.clone();
    candidates.extend(current);
    candidates.sort_by_key(|rules| std::cmp::Reverse(rules.len()));
    let mut recorded: Option<Vec<Rule>> = None;
    let mut kept: Vec<Rule> = native.to_vec();
    let mut dropped = false;
    for offset in (0..native.len()).rev() {
        if let Some(found) = candidates
            .iter()
            .find(|candidate| starts_with(native, candidate, offset))
        {
            kept = native[(offset + found.len()).min(native.len())..].to_vec();
            recorded = Some(found.clone());
            break;
        }
    }
    if recorded.is_none() {
        let mut known: Vec<Vec<Rule>> = [
            RuntimeMode::FullAccess,
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
        ]
        .iter()
        .map(permission_rules)
        .collect();
        known.sort_by_key(|rules| std::cmp::Reverse(rules.len()));
        if let Some(found) = known
            .iter()
            .find(|candidate| starts_with(native, candidate, 0))
        {
            kept = native[found.len()..].to_vec();
        } else if native.first().is_some_and(|first| {
            first.permission == "*"
                && first.pattern == "*"
                && (first.action == "allow" || first.action == "deny")
        }) {
            kept = native
                .iter()
                .filter(|rule| rule.action == "deny" || rule.action == "ask")
                .cloned()
                .collect();
            dropped = native.iter().any(|rule| rule.action == "allow");
        }
    }
    if let Some(recorded) = recorded
        && (recorded.len() != base.len() || !starts_with(&recorded, &base, 0))
        && !previous
            .iter()
            .any(|item| item.len() == recorded.len() && starts_with(item, &recorded, 0))
    {
        previous.push(recorded);
    }
    let owns_deny = owns_subagent_deny(native, metadata);
    let mut merged = metadata.cloned().unwrap_or_default();
    if !previous.is_empty() {
        let start = previous.len().saturating_sub(16);
        let recent: Vec<Value> = previous[start..]
            .iter()
            .map(|rules| rules_json(rules))
            .collect();
        merged.insert("goatPreviousPermissionBases".into(), Value::Array(recent));
    }
    merged.insert("goatPermissionBase".into(), rules_json(&base));
    merged.insert("goatSubagentDeny".into(), Value::Bool(owns_deny));
    let mut permission = base;
    permission.extend(kept);
    ResumePolicy {
        permission,
        metadata: merged,
        dropped_unverified_allows: dropped,
    }
}

/// Port of `permissions.ts:95-97` (`permissionUpdateNeeded`): rewrite only when the effective rules differ.
pub(super) fn permission_update_needed(native: &[Rule], desired: &[Rule]) -> bool {
    native.len() != desired.len() || !starts_with(native, desired, 0)
}

/// Port of `permissions.ts:100-103` (`questionId`): `question-<i>-<slug of header>`.
pub(super) fn question_id(index: usize, header: &str) -> String {
    let lower = header.trim().to_lowercase();
    let mut slug = String::new();
    let mut in_run = false;
    for ch in lower.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-' {
            slug.push(ch);
            in_run = false;
        } else if !in_run {
            slug.push('-');
            in_run = true;
        }
    }
    if slug.is_empty() {
        format!("question-{index}")
    } else {
        format!("question-{index}-{slug}")
    }
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
