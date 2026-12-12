//! Agent (MCP) inputs and results for the six v1 `project.*` tools, lifted from GOAT v1 at 916b5ccc1b2:
//! `apps/server/src/mcp/toolkits/project/tools.ts:71-128` (parameters and success schemas),
//! `packages/contracts/src/project.ts:194-222` (`ProjectCreatePayload`, `ProjectUpdatePayload`),
//! `packages/contracts/src/sourceControl.ts:51-83` (clone) and
//! `apps/server/src/mcp/toolkits/keyedParameters.ts:5-12` (`clientRequestId`). The host keeps the retry
//! receipts of create and delete in `projects.json` ([crate::ProjectReceipt]).
//!
//! These are tool inputs: an absent optional field means "not given". In [ProjectUpdateInput] a
//! nullable field reads absent (unchanged), `null` (clear) or a value (set), as v1
//! `Schema.optional(Schema.NullOr(..))`.

use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use crate::card::ThreadEnvModeKnown;
use crate::ids::{ProjectId, ProviderInstanceId};
use crate::model::{ModelSelection, ProviderOptionSelection, ProviderOptionSelectionValue};
use crate::project::{
    KnownProjectIcon, Project, ProjectScript, ProjectText, SourceControlProviderKind, text_type,
};
use crate::project::{
    ProjectEmoji, ProjectIconColor, ProjectLucideIconName, ProjectMonogramText, ProjectScriptIcon,
};

// Input-only schema companions: persisted project records remain forward compatible. The UI's project
// frames (ClientFrame create_project / update_project, C5-15) use the same ones.
#[derive(Deserialize, JsonSchema, TS)]
#[serde(untagged)]
pub(crate) enum ClosedOptionValue {
    Text(ProjectText),
    Flag(bool),
}
#[derive(Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClosedProviderOptionSelection {
    pub id: ProjectText,
    pub value: ClosedOptionValue,
}
#[derive(Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClosedModelSelection {
    pub instance_id: ProviderInstanceId,
    pub model: ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<ClosedProviderOptionSelection>")]
    #[ts(optional)]
    pub options: Option<Vec<ClosedProviderOptionSelection>>,
}
pub(crate) fn present_client_selection<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<ModelSelection>>, D::Error> {
    let selection = crate::serde_util::present_nullable::<D, ClosedModelSelection>(d)?
        .map(|v| v.map(Into::into));
    if selection
        .as_ref()
        .and_then(|v| v.as_ref())
        .is_some_and(|v| !valid_client_model_selection(v))
    {
        return Err(de::Error::custom("invalid model selection"));
    }
    Ok(selection)
}

/// Validate a stored or input selection without discarding unknown fields.
pub fn valid_client_model_selection_value(value: serde_json::Value) -> bool {
    let Ok(selection) = serde_json::from_value::<ClosedModelSelection>(value) else {
        return false;
    };
    let id = selection.instance_id.as_str();
    !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

pub fn valid_client_model_selection(selection: &ModelSelection) -> bool {
    serde_json::to_value(selection)
        .ok()
        .is_some_and(valid_client_model_selection_value)
}
impl From<ClosedModelSelection> for ModelSelection {
    fn from(value: ClosedModelSelection) -> Self {
        Self {
            instance_id: value.instance_id,
            model: value.model.as_str().to_owned(),
            options: value.options.map(|options| {
                options
                    .into_iter()
                    .map(|option| ProviderOptionSelection {
                        id: option.id.as_str().to_owned(),
                        value: match option.value {
                            ClosedOptionValue::Text(text) => {
                                ProviderOptionSelectionValue::Text(text.as_str().to_owned())
                            }
                            ClosedOptionValue::Flag(flag) => {
                                ProviderOptionSelectionValue::Flag(flag)
                            }
                        },
                    })
                    .collect()
            }),
        }
    }
}
#[allow(dead_code)]
#[derive(JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClosedProjectScript {
    pub id: ProjectText,
    pub name: ProjectText,
    pub command: ProjectText,
    pub icon: ProjectScriptIcon,
    pub run_on_worktree_create: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    pub run_on_settle: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    pub stop_on_settle: Option<bool>,
    /// Runs when a thread's run completes; GOAT records its exit code beside the reported tests.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    pub run_as_check: Option<bool>,
    /// Lets the check also run for threads in the shared checkout.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    pub check_in_shared_checkout: Option<bool>,
    #[serde(
        rename = "async",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(rename = "async", with = "bool")]
    pub run_async: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "ProjectText")]
    pub preview_url: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    pub auto_open_preview: Option<bool>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum ClosedProjectIcon {
    Lucide {
        name: ProjectLucideIconName,
        color: ProjectIconColor,
    },
    Emoji {
        emoji: ProjectEmoji,
    },
    Monogram {
        text: ProjectMonogramText,
        color: ProjectIconColor,
    },
}
fn closed_icon<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<KnownProjectIcon>>, D::Error> {
    let icon = Option::<ClosedProjectIcon>::deserialize(d)?;
    Ok(Some(icon.map(|v| match v {
        ClosedProjectIcon::Lucide { name, color } => KnownProjectIcon::Lucide { name, color },
        ClosedProjectIcon::Emoji { emoji } => KnownProjectIcon::Emoji { emoji },
        ClosedProjectIcon::Monogram { text, color } => KnownProjectIcon::Monogram { text, color },
    })))
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

text_type! {
    /// v1 `OrchestratorMcpHost` (orchestratorMcp.ts:123): another machine's host name, at most 255.
    McpHost { max: Some(255), raw_max: false, pattern: None }
}
text_type! {
    /// v1 `KeyedClientRequestId` (keyedParameters.ts:5): the retry key of a write, at most 256. A repeat
    /// with the same key and arguments returns the first call's result; the same key with other
    /// arguments, or for another tool or project, is refused.
    KeyedClientRequestId { max: Some(256), raw_max: false, pattern: None }
}

fn list_limit<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let v = u32::deserialize(d)?;
    if !(1..=100).contains(&v) {
        return Err(de::Error::custom("limit must be 1 to 100"));
    }
    Ok(Some(v))
}

/// `project.list` parameters (tools.ts:74-78).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectListInput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    /// Offset into the current project snapshot (v1 NonNegativeInt).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub cursor: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "list_limit"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", extend("minimum" = 1, "maximum" = 100))]
    pub limit: Option<u32>,
}

/// `project.list` success (tools.ts:79-83).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListResult {
    pub projects: Vec<Project>,
    /// Required, `null` on the last page (v1 `Schema.NullOr(NonNegativeInt)`).
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[ts(as = "Option<u64>")]
    #[schemars(with = "crate::serde_util::Nullable<u64>")]
    pub next_cursor: Option<u64>,
    /// The SSH host this came from; absent for this environment.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

/// `project.read` parameters (tools.ts:89).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectReadInput {
    pub project_id: ProjectId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
}

/// `project.read` success (tools.ts:90): the project, and the host it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectReadResult {
    #[serde(flatten)]
    #[ts(flatten)]
    pub project: Project,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

/// `project.create` parameters (tools.ts:96-101; `ProjectCreatePayload` project.ts:194-200 with
/// `workspaceRoot` optional: without it GOAT creates a Git repository from the title in its own
/// projects folder).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCreateInput {
    pub title: ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub workspace_root: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub create_workspace_root_if_missing: Option<bool>,
    /// Absent or null: no default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable, as = "Option<ClosedModelSelection>")]
    #[schemars(with = "Option<ClosedModelSelection>")]
    pub default_model_selection: Option<ModelSelection>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ClosedProjectScript>")]
    pub scripts: Option<Vec<ProjectScript>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "KeyedClientRequestId")]
    pub client_request_id: Option<KeyedClientRequestId>,
}

/// `project.create` success (tools.ts:102): the project; `commitError` explains a failed first commit
/// of a title-only creation (the project exists either way).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateResult {
    #[serde(flatten)]
    #[ts(flatten)]
    pub project: Project,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub commit_error: Option<String>,
}

/// `project.update` parameters (tools.ts:108; `ProjectUpdatePayload` project.ts:203-222). Omitted fields
/// stay unchanged. The result is the updated [Project].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectUpdateInput {
    pub project_id: ProjectId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub title: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub workspace_root: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[ts(optional, as = "Option<Option<ClosedModelSelection>>")]
    #[schemars(with = "Option<ClosedModelSelection>")]
    pub default_model_selection: Option<Option<ModelSelection>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub auto_pull: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub repository_actions_enabled: Option<bool>,
    /// v1 `ProjectIconOverride`: only the known kinds are accepted from a tool.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ClosedProjectIcon>")]
    pub project_icon: Option<Option<KnownProjectIcon>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ProjectText>")]
    pub favicon_path: Option<Option<ProjectText>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ThreadEnvModeKnown>")]
    pub default_thread_env_mode: Option<Option<ThreadEnvModeKnown>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ClosedProjectScript>")]
    pub scripts: Option<Vec<ProjectScript>>,
    /// The task folder's members (P15-PR5, [crate::TaskFolderMemberInput]); the list replaces the
    /// current one, and an empty list makes the project a single folder again.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<crate::TaskFolderMemberInput>")]
    pub member_roots: Option<Vec<crate::TaskFolderMemberInput>>,
    /// The project's secrets ([crate::ProjectSecrets]); null removes them. Set by a person in GOAT:
    /// an agent's `project.update` that sets them (or a member's) is refused.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ProjectSecrets>")]
    pub secrets: Option<Option<crate::ProjectSecrets>>,
    /// Pinned projects lead project pickers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub pinned: Option<bool>,
    /// Archived projects leave pickers; threads and files are kept.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub archived: Option<bool>,
}

/// `project.delete` parameters (tools.ts:113-117). A project with threads needs `force: true`; its
/// threads are deleted first, the repository directory stays. The result is the deleted [Project].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectDeleteInput {
    pub project_id: ProjectId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub force: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "KeyedClientRequestId")]
    pub client_request_id: Option<KeyedClientRequestId>,
}

/// `open_project_folder` success (C5-15; v1 `ProjectService.bootstrap`'s result,
/// `apps/server/src/project/ProjectService.ts:531-537` @ 916b5ccc1b2): the project the folder belongs
/// to, and whether this command created it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectOpened {
    pub project: Project,
    /// True when no live project had the folder and this command added one.
    pub created: bool,
}

/// v1 `SourceControlCloneProtocol` (sourceControl.ts:51), a tool input, so closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceControlCloneProtocol {
    Auto,
    Ssh,
    Https,
}

impl<'de> Deserialize<'de> for SourceControlCloneProtocol {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            String::deserialize(d).map_err(|_| de::Error::custom("invalid clone protocol"))?;
        match value.as_str() {
            "auto" => Ok(Self::Auto),
            "ssh" => Ok(Self::Ssh),
            "https" => Ok(Self::Https),
            _ => Err(de::Error::custom("invalid clone protocol")),
        }
    }
}

/// `project.clone` parameters (v1 `SourceControlCloneRepositoryInput`, sourceControl.ts:69-75). It only
/// clones; register the returned `cwd` with `project.create`. A nonempty destination is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCloneInput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SourceControlProviderKind")]
    pub provider: Option<SourceControlProviderKind>,
    /// owner/name on the provider.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub repository: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub remote_url: Option<ProjectText>,
    pub destination_path: ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SourceControlCloneProtocol")]
    pub protocol: Option<SourceControlCloneProtocol>,
}

/// v1 `SourceControlRepositoryInfo` (sourceControl.ts:54-59).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceControlRepositoryInfo {
    pub provider: SourceControlProviderKind,
    pub name_with_owner: ProjectText,
    pub url: ProjectText,
    pub ssh_url: ProjectText,
}

/// `project.clone` success (v1 `SourceControlCloneRepositoryResult`, sourceControl.ts:78-82).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCloneResult {
    pub cwd: ProjectText,
    pub remote_url: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<SourceControlRepositoryInfo>")]
    pub repository: Option<SourceControlRepositoryInfo>,
}

/// SHA-256 of the canonical JSON of a normalized, deserialized tool input, excluding its retry key.
/// JSON object keys are sorted recursively. Deserialize into the input type before calling this.
pub fn project_args_digest<T: Serialize>(input: &T) -> Result<String, serde_json::Error> {
    use sha2::{Digest, Sha256};
    fn sort(v: serde_json::Value) -> serde_json::Value {
        match v {
            serde_json::Value::Object(m) => {
                let sorted: std::collections::BTreeMap<_, _> =
                    m.into_iter().map(|(k, v)| (k, sort(v))).collect();
                serde_json::Value::Object(sorted.into_iter().collect())
            }
            serde_json::Value::Array(a) => {
                serde_json::Value::Array(a.into_iter().map(sort).collect())
            }
            other => other,
        }
    }
    let mut value = serde_json::to_value(input)?;
    if let Some(map) = value.as_object_mut() {
        map.remove("clientRequestId");
    }
    let bytes = serde_json::to_vec(&sort(value))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl<'de> Deserialize<'de> for ProjectListInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub host: Option<McpHost>,
            /// Offset into the current project snapshot (v1 NonNegativeInt).
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "crate::serde_util::safe_u64_opt"
            )]
            pub cursor: Option<u64>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "list_limit"
            )]
            pub limit: Option<u32>,
        }
        let mut unknown = false;
        let raw: Raw = serde_ignored::deserialize(deserializer, |_| unknown = true)
            .map_err(|_| de::Error::custom("invalid project input"))?;
        if unknown {
            return Err(de::Error::custom("invalid project input"));
        }
        Ok(Self {
            host: raw.host,
            cursor: raw.cursor,
            limit: raw.limit,
        })
    }
}

impl<'de> Deserialize<'de> for ProjectReadInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pub project_id: ProjectId,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub host: Option<McpHost>,
        }
        let mut unknown = false;
        let raw: Raw = serde_ignored::deserialize(deserializer, |_| unknown = true)
            .map_err(|_| de::Error::custom("invalid project input"))?;
        if unknown {
            return Err(de::Error::custom("invalid project input"));
        }
        Ok(Self {
            project_id: raw.project_id,
            host: raw.host,
        })
    }
}

impl<'de> Deserialize<'de> for ProjectCreateInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pub title: ProjectText,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub workspace_root: Option<ProjectText>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub create_workspace_root_if_missing: Option<bool>,
            /// Absent or null: no default model.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub default_model_selection: Option<ClosedModelSelection>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub scripts: Option<Vec<ProjectScript>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub client_request_id: Option<KeyedClientRequestId>,
        }
        let mut unknown = false;
        let raw: Raw = serde_ignored::deserialize(deserializer, |_| unknown = true)
            .map_err(|_| de::Error::custom("invalid project input"))?;
        if unknown {
            return Err(de::Error::custom("invalid project input"));
        }
        Ok(Self {
            title: raw.title,
            workspace_root: raw.workspace_root,
            create_workspace_root_if_missing: raw.create_workspace_root_if_missing,
            default_model_selection: raw.default_model_selection.map(Into::into),
            scripts: raw.scripts,
            client_request_id: raw.client_request_id,
        })
    }
}

impl<'de> Deserialize<'de> for ProjectUpdateInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pub project_id: ProjectId,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub title: Option<ProjectText>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub workspace_root: Option<ProjectText>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nullable"
            )]
            pub default_model_selection: Option<Option<ClosedModelSelection>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub auto_pull: Option<bool>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            pub repository_actions_enabled: Option<bool>,
            /// v1 `ProjectIconOverride`: only the known kinds are accepted from a tool.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "closed_icon"
            )]
            pub project_icon: Option<Option<KnownProjectIcon>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nullable"
            )]
            pub favicon_path: Option<Option<ProjectText>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nullable"
            )]
            pub default_thread_env_mode: Option<Option<ThreadEnvModeKnown>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub scripts: Option<Vec<ProjectScript>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub member_roots: Option<Vec<crate::TaskFolderMemberInput>>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nullable"
            )]
            pub secrets: Option<Option<crate::ProjectSecrets>>,
            /// Pinned projects lead project pickers.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub pinned: Option<bool>,
            /// Archived projects leave pickers; threads and files are kept.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub archived: Option<bool>,
        }
        let mut unknown = false;
        let raw: Raw = serde_ignored::deserialize(deserializer, |_| unknown = true)
            .map_err(|_| de::Error::custom("invalid project input"))?;
        if unknown {
            return Err(de::Error::custom("invalid project input"));
        }
        Ok(Self {
            project_id: raw.project_id,
            title: raw.title,
            workspace_root: raw.workspace_root,
            default_model_selection: raw.default_model_selection.map(|v| v.map(Into::into)),
            auto_pull: raw.auto_pull,
            repository_actions_enabled: raw.repository_actions_enabled,
            project_icon: raw.project_icon,
            favicon_path: raw.favicon_path,
            default_thread_env_mode: raw.default_thread_env_mode,
            scripts: raw.scripts,
            member_roots: raw.member_roots,
            secrets: raw.secrets,
            pinned: raw.pinned,
            archived: raw.archived,
        })
    }
}

impl<'de> Deserialize<'de> for ProjectDeleteInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pub project_id: ProjectId,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub force: Option<bool>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub client_request_id: Option<KeyedClientRequestId>,
        }
        let mut unknown = false;
        let raw: Raw = serde_ignored::deserialize(deserializer, |_| unknown = true)
            .map_err(|_| de::Error::custom("invalid project input"))?;
        if unknown {
            return Err(de::Error::custom("invalid project input"));
        }
        Ok(Self {
            project_id: raw.project_id,
            force: raw.force,
            client_request_id: raw.client_request_id,
        })
    }
}

impl<'de> Deserialize<'de> for ProjectCloneInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub provider: Option<SourceControlProviderKind>,
            /// owner/name on the provider.
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub repository: Option<ProjectText>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub remote_url: Option<ProjectText>,
            pub destination_path: ProjectText,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "crate::serde_util::present_nonnull"
            )]
            pub protocol: Option<SourceControlCloneProtocol>,
        }
        let mut unknown = false;
        let raw: Raw = serde_ignored::deserialize(deserializer, |_| unknown = true)
            .map_err(|_| de::Error::custom("invalid project input"))?;
        if unknown {
            return Err(de::Error::custom("invalid project input"));
        }
        Ok(Self {
            provider: raw.provider,
            repository: raw.repository,
            remote_url: raw.remote_url,
            destination_path: raw.destination_path,
            protocol: raw.protocol,
        })
    }
}
