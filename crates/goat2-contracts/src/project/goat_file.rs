//! Checked-in repository `goat.json` contracts ([GoatProjectFile], [GoatProjectFileScript],
//! [GoatProjectFileWorktree]) and `worktree.agentRules` sanitization.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use super::{
    GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS, GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS,
    GOAT_PROJECT_FILE_MAX_AGENT_RULES, GOAT_PROJECT_FILE_MAX_BUILD_OUTPUTS,
    GOAT_PROJECT_FILE_MAX_SCRIPTS, GOAT_PROJECT_FILE_MAX_SPARSE_EXCLUDE,
    GOAT_PROJECT_FILE_MAX_SYMLINK_DIRECTORIES, GoatProjectFilePath, ProjectScriptIcon, ProjectText,
    WorktreeSubmodules,
};
use crate::card::ThreadEnvMode;

/// v1 GoatProjectFileScript (goatProjectFile.ts:25-87). Every field but name and command may be
/// absent; v1 refuses null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoatProjectFileScript {
    pub name: ProjectText,
    pub command: ProjectText,
    /// Defaults to play.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectScriptIcon")]
    pub icon: Option<ProjectScriptIcon>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_on_worktree_create: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_on_settle: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub stop_on_settle: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_as_check: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub check_in_shared_checkout: Option<bool>,
    /// Only for runOnWorktreeCreate scripts; v1 default true.
    #[serde(
        rename = "async",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(rename = "async", optional)]
    #[schemars(rename = "async", with = "bool")]
    pub run_async: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub preview_url: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub auto_open_preview: Option<bool>,
}

fn bounded_vec<'de, D, T, const MAX: usize>(d: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let items = Vec::<T>::deserialize(d)?;
    if items.len() > MAX {
        return Err(de::Error::custom(format!("at most {MAX} entries")));
    }
    Ok(Some(items))
}

/// What `worktree.agentRules` accepts on disk: one rule or a list of rules.
#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum GoatProjectFileAgentRulesInput {
    One(String),
    Many(Vec<String>),
}

/// Clamps and sanitizes `worktree.agentRules` (see [GoatProjectFileWorktree::agent_rules]).
pub fn sanitize_agent_rules<I: IntoIterator<Item = String>>(rules: I) -> Vec<String> {
    let mut kept = Vec::new();
    let mut total = 0;
    for rule in rules {
        if kept.len() == GOAT_PROJECT_FILE_MAX_AGENT_RULES
            || total == GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS
        {
            break;
        }
        let one_line = rule
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>();
        let words = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
        let room = GOAT_PROJECT_FILE_AGENT_RULE_MAX_CHARS
            .min(GOAT_PROJECT_FILE_AGENT_RULES_MAX_TOTAL_CHARS - total);
        let cut = words.chars().take(room).collect::<String>();
        let cut = cut.trim_end();
        if cut.is_empty() {
            continue;
        }
        total += cut.chars().count();
        kept.push(cut.to_owned());
    }
    kept
}

fn agent_rules<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let rules = match GoatProjectFileAgentRulesInput::deserialize(d)
        .map_err(|_| de::Error::custom("agentRules must be a string or a list of strings"))?
    {
        GoatProjectFileAgentRulesInput::One(rule) => vec![rule],
        GoatProjectFileAgentRulesInput::Many(rules) => rules,
    };
    Ok(Some(sanitize_agent_rules(rules)))
}

/// `worktree` in `goat.json`: settings for this repository's GOAT-managed worktrees. Unknown keys
/// are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoatProjectFileWorktree {
    /// Rules GOAT adds to the instructions of every agent working in one of this repository's
    /// managed worktrees, after its built-in worktree rules: one string or a list. Each rule becomes
    /// one line (control characters and runs of whitespace become one space) and keeps at most 400
    /// characters; at most 16 rules and 2,000 characters in total are kept, the rest is dropped.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "agent_rules"
    )]
    #[ts(optional, type = "string | Array<string>")]
    #[schemars(with = "GoatProjectFileAgentRulesInput")]
    pub agent_rules: Option<Vec<String>>,
}

/// v1 GoatProjectFile (goatProjectFile.ts:90-141): `goat.json` at the repository root. Read when a
/// thread of that project starts (PRD). Unknown keys are ignored, as in v1.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoatProjectFile {
    /// Usually [GOAT_PROJECT_FILE_SCHEMA_URL].
    #[serde(
        rename = "$schema",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(rename = "$schema", optional)]
    #[schemars(rename = "$schema", with = "String")]
    pub schema: Option<String>,
    /// Workspace-relative path to the project icon.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "GoatProjectFilePath")]
    pub icon_path: Option<GoatProjectFilePath>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadEnvMode")]
    pub default_thread_env_mode: Option<ThreadEnvMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "WorktreeSubmodules")]
    pub worktree_submodules: Option<WorktreeSubmodules>,
    /// Repository-relative directories new worktrees leave out (sparse checkout).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_SPARSE_EXCLUDE>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFilePath>", length(max = 32))]
    pub worktree_sparse_exclude: Option<Vec<GoatProjectFilePath>>,
    /// Repository-relative directories symlinked from the project checkout into new worktrees.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_SYMLINK_DIRECTORIES>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFilePath>", length(max = 32))]
    pub symlink_directories: Option<Vec<GoatProjectFilePath>>,
    /// Repository-relative build output paths recognized as regenerable artifacts.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_BUILD_OUTPUTS>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFilePath>", length(max = 32))]
    pub build_outputs: Option<Vec<GoatProjectFilePath>>,
    /// Settings for this repository's GOAT-managed worktrees.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "GoatProjectFileWorktree")]
    pub worktree: Option<GoatProjectFileWorktree>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bounded_vec::<_, _, GOAT_PROJECT_FILE_MAX_SCRIPTS>"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<GoatProjectFileScript>", length(max = 50))]
    pub scripts: Option<Vec<GoatProjectFileScript>>,
}
