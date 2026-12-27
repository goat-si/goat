//! Permission rulesets for OpenCode 1.x sessions and their native child sessions.
//!
//! Port of `apps/engine-helper/src/engines/opencode/permissions.ts` (itself adapted from v1
//! `permissionRules.ts`). Rules stay in OpenCode's wire shape (`{permission, pattern, action}`); session
//! metadata keeps GOAT's installed base (`goatPermissionBase`), earlier bases
//! (`goatPreviousPermissionBases`) and whether GOAT owns the trailing subagent deny
//! (`goatSubagentDeny`) and Plan mode's edit deny (`goatPlanDeny`).
//!
//! OpenCode (1.15) adds the rules of a session update to the ones the session has, and the last matching rule
//! wins. Every base starts with a rule for everything, so only the last base and what follows it are in force.
//! A child gets the denies and folder rules of its parent's whole list, old ones included.

use std::path::{Component, Path, PathBuf};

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

/// The rule Plan mode adds after every other rule but [subagent_deny]: OpenCode's own plan agent
/// denies edits too, but the session's rules come after the agent's and would allow them again.
pub(super) fn plan_deny() -> Rule {
    Rule::new("edit", "*", "deny")
}

/// Session metadata: whether GOAT appended [plan_deny].
const PLAN_DENY_KEY: &str = "goatPlanDeny";

/// Allow rules for the extra folders the person gave a thread: each folder and what is in it. A folder that a
/// pattern could widen (relative, a whole drive, with ".." or a wildcard in its name) gets no rule, so OpenCode asks.
pub(super) fn external_directory_rules(additional_workspace_roots: &[PathBuf]) -> Vec<Rule> {
    let mut rules: Vec<Rule> = Vec::new();
    for root in additional_workspace_roots {
        let Some(root) = scoped_root(root) else {
            continue;
        };
        for pattern in [root.clone(), format!("{root}/**")] {
            let rule = Rule::new("external_directory", &pattern, "allow");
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
    if matches!(mode, RuntimeMode::AutoAcceptEdits | RuntimeMode::Auto) {
        rules.push(Rule::new("edit", "*", "allow"));
    }
    rules
}

/// GOAT's base of one session: [permission_rules] and what opens the thread's folders ([external_directory_rules]).
/// They are part of the base, so the next base replaces them and no folder outlives its grant.
pub(super) fn session_base(mode: &RuntimeMode, folders: &[Rule]) -> Vec<Rule> {
    let mut base = permission_rules(mode);
    base.extend_from_slice(folders);
    base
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

/// GOAT's base of every runtime mode, the longest first.
fn known_bases() -> Vec<Vec<Rule>> {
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
    known
}

/// Where the last of `bases` (the longest first) starts in `rules`, and which one it is.
fn last_base<'a>(rules: &[Rule], bases: &'a [Vec<Rule>]) -> Option<(usize, &'a Vec<Rule>)> {
    (0..rules.len()).rev().find_map(|offset| {
        bases
            .iter()
            .find(|base| starts_with(rules, base, offset))
            .map(|base| (offset, base))
    })
}

/// A child's own deny and ask rules in order, each once: without the blocks it inherited from its parent's bases and
/// without GOAT's subagent deny. Edit denies are all kept, because one of them can be Plan mode's.
fn child_restrictions(
    parent: &[Rule],
    native: &[Rule],
    previous_parents: &[Vec<Rule>],
    metadata: Option<&Map<String, Value>>,
) -> Vec<Rule> {
    let native = if owns_subagent_deny(native, metadata) {
        &native[..native.len() - 1]
    } else {
        native
    };
    // Once GOAT wrote the child's policy, what came before it is no longer in force.
    let recorded: Vec<Vec<Rule>> = metadata
        .and_then(|m| m.get("goatPermissionBase"))
        .and_then(parse_base)
        .into_iter()
        .collect();
    let native = match last_base(native, &recorded) {
        Some((offset, _)) => &native[offset..],
        None => native,
    };
    let inherited = inherited_only(parent);
    let mut sources: Vec<Vec<Rule>> = previous_parents.to_vec();
    sources.extend(parent_permission_bases(&[], metadata));
    sources.extend(known_bases());
    sources.push(parent.to_vec());
    let mut blocks: Vec<Vec<Rule>> = sources
        .iter()
        .flat_map(|rules| [rules.clone(), inherited_only(rules)])
        .filter(|rules| !rules.is_empty())
        .collect();
    blocks.sort_by_key(|rules| std::cmp::Reverse(rules.len()));
    let mut local: Vec<Rule> = Vec::new();
    // Where the parent session's rules start: in front of them are the edit denies of the parent's agent.
    let mut session = None;
    let mut offset = 0;
    while offset < native.len() {
        if let Some(block) = blocks
            .iter()
            .find(|rules| starts_with(native, rules, offset))
        {
            offset += block.len();
            // A later base of the parent ended the Plan mode before it.
            let start = *session.get_or_insert(local.len());
            let ended = local.split_off(start);
            local.extend(ended.into_iter().filter(|rule| *rule != plan_deny()));
        } else {
            local.push(native[offset].clone());
            offset += 1;
        }
    }
    local.retain(|rule| {
        *rule == plan_deny()
            || ((rule.action == "deny" || rule.action == "ask") && !inherited.contains(rule))
    });
    // The last of equal rules is the one that counts.
    let mut rules: Vec<Rule> = Vec::new();
    for (index, rule) in local.iter().enumerate() {
        if *rule == plan_deny() || !local[index + 1..].contains(rule) {
            rules.push(rule.clone());
        }
    }
    rules
}

/// Port of `permissions.ts:32-49` (`childPermissionRules`): a child gets the parent's current base,
/// keeps its own deny and ask rules (never broadens with child allows), drops blocks it inherited
/// from earlier parent bases, and ends with GOAT's subagent deny when subagents are off. A child that was created in
/// Plan mode keeps the edit deny it inherited.
pub(super) fn child_permission_rules(
    base: &[Rule],
    native: &[Rule],
    previous_parents: &[Vec<Rule>],
    subagents_denied: bool,
    metadata: Option<&Map<String, Value>>,
) -> Vec<Rule> {
    let mut rules = base.to_vec();
    rules.extend(child_restrictions(base, native, previous_parents, metadata));
    if subagents_denied {
        rules.push(subagent_deny());
    }
    rules
}

/// Whether GOAT wrote this session's policy: it recorded its base, or the rules hold a whole one. What a child
/// inherits never does, because OpenCode leaves the base's allow and ask rules out.
pub(super) fn has_written_policy(native: &[Rule], metadata: Option<&Map<String, Value>>) -> bool {
    metadata
        .and_then(|m| m.get("goatPermissionBase"))
        .and_then(parse_base)
        .is_some()
        || last_base(native, &known_bases()).is_some()
}

/// Whether the rules after a session's base hold a [plan_deny] that GOAT appended.
pub(super) fn owns_plan_deny(metadata: Option<&Map<String, Value>>) -> bool {
    metadata.and_then(|m| m.get(PLAN_DENY_KEY)) == Some(&Value::Bool(true))
}

/// Add [plan_deny] to the end of a session's rules, in front of a trailing subagent deny, which is recognized
/// by its place.
fn push_plan_deny(rules: &mut Vec<Rule>) {
    let last = rules.len() - usize::from(rules.last() == Some(&subagent_deny()));
    rules.insert(last, plan_deny());
}

/// The policy of a root session that has the native rules: [resume_permission_rules] with Plan mode's edit deny.
pub(super) fn session_policy(
    base: &[Rule],
    plan: bool,
    native: &[Rule],
    metadata: Option<&Map<String, Value>>,
) -> ResumePolicy {
    let owned = owns_plan_deny(metadata);
    let mut policy = resume_permission_rules(base, native, metadata);
    let base = base.len();
    let added = policy.permission[base..]
        .iter()
        .rposition(|rule| *rule == plan_deny());
    if let Some(index) = added.filter(|_| owned) {
        policy.permission.remove(base + index);
    }
    if plan {
        push_plan_deny(&mut policy.permission);
    }
    if plan || owned {
        policy.metadata.insert(PLAN_DENY_KEY.into(), json!(plan));
    }
    policy
}

/// What a root session gives its children.
pub(super) struct Parent<'a> {
    /// Its [session_base].
    pub base: &'a [Rule],
    pub plan: bool,
    /// The parent had [plan_deny] until now, so a child may have inherited it.
    pub was_plan: bool,
    pub subagents_denied: bool,
}

/// The policy of a native child: [child_permission_rules] with Plan mode's edit deny, and its metadata.
pub(super) fn child_policy(
    parent: &Parent<'_>,
    native: &[Rule],
    previous_parents: &[Vec<Rule>],
    metadata: Option<&Map<String, Value>>,
) -> (Vec<Rule>, Map<String, Value>) {
    let base = parent.base;
    let owned = owns_plan_deny(metadata);
    let mut own = child_restrictions(base, native, previous_parents, metadata);
    if owned {
        // GOAT added the last one. One before it is the child's own.
        if let Some(index) = own.iter().rposition(|rule| *rule == plan_deny()) {
            own.remove(index);
        }
    } else if parent.was_plan {
        // The child was created in Plan mode, so its edit denies are the plan agent's and the parent's.
        own.retain(|rule| *rule != plan_deny());
    }
    let mut seen = false;
    own.retain(|rule| *rule != plan_deny() || !std::mem::replace(&mut seen, true));
    let mut rules = base.to_vec();
    rules.extend(own);
    if parent.subagents_denied {
        rules.push(subagent_deny());
    }
    if parent.plan {
        push_plan_deny(&mut rules);
    }
    let owned = owned || parent.was_plan;
    let mut recorded = metadata.cloned().unwrap_or_default();
    recorded.insert("goatPermissionBase".into(), rules_json(base));
    recorded.insert("goatSubagentDeny".into(), json!(parent.subagents_denied));
    if parent.plan || owned {
        recorded.insert(PLAN_DENY_KEY.into(), json!(parent.plan));
    }
    (rules, recorded)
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
    base: &[Rule],
    native: &[Rule],
    metadata: Option<&Map<String, Value>>,
) -> ResumePolicy {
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
    if let Some((offset, found)) = last_base(native, &candidates) {
        kept = native[offset + found.len()..].to_vec();
        recorded = Some(found.clone());
    }
    if recorded.is_none() {
        if let Some((offset, found)) = last_base(native, &known_bases()) {
            // Nobody recorded which folders were open then, so none stays open.
            let is_folder =
                |rule: &&Rule| rule.permission == "external_directory" && rule.action == "allow";
            let after = native[offset + found.len()..].iter();
            kept = after.skip_while(is_folder).cloned().collect();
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
        && (recorded.len() != base.len() || !starts_with(&recorded, base, 0))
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
    merged.insert("goatPermissionBase".into(), rules_json(base));
    merged.insert("goatSubagentDeny".into(), Value::Bool(owns_deny));
    let mut permission = base.to_vec();
    permission.extend(kept);
    ResumePolicy {
        permission,
        metadata: merged,
        dropped_unverified_allows: dropped,
    }
}

/// Port of `permissions.ts:95-97` (`permissionUpdateNeeded`): write only when the effective rules differ. The desired
/// rules start with a base, so they are in force when the session's rules end with them.
pub(super) fn permission_update_needed(native: &[Rule], desired: &[Rule]) -> bool {
    !native.ends_with(desired)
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
