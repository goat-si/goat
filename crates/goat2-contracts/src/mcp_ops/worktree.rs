//! MCP `worktree.*` inputs, setup and continuation statuses and results.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpHandoffInput {
    pub branch: GitRefName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "GitRefName")]
    pub base_ref: Option<GitRefName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub start_from_origin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub run_setup_script: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ContinuationPrompt")]
    pub continuation_prompt: Option<ContinuationPrompt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpHandoffInputRaw {
    branch: GitRefName,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    base_ref: Option<GitRefName>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    start_from_origin: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    run_setup_script: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    continuation_prompt: Option<ContinuationPrompt>,
}
impl<'de> Deserialize<'de> for WorktreeMcpHandoffInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpHandoffInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            branch: raw.branch,
            base_ref: raw.base_ref,
            start_from_origin: raw.start_from_origin,
            run_setup_script: raw.run_setup_script,
            continuation_prompt: raw.continuation_prompt,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpInventoryInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub repo: Option<ProjectText>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpInventoryInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    repo: Option<ProjectText>,
}
impl<'de> Deserialize<'de> for WorktreeMcpInventoryInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpInventoryInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            host: raw.host,
            repo: raw.repo,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpRemoveInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub path: Option<ProjectText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub force: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub delete_branch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub delete_unsaved_branch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "KeyedClientRequestId")]
    pub client_request_id: Option<KeyedClientRequestId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpRemoveInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    path: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    thread_id: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    force: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    delete_branch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    delete_unsaved_branch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    client_request_id: Option<KeyedClientRequestId>,
}
impl<'de> Deserialize<'de> for WorktreeMcpRemoveInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpRemoveInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            host: raw.host,
            path: raw.path,
            thread_id: raw.thread_id.map(|id| ThreadId::new(id.as_str())),
            force: raw.force,
            delete_branch: raw.delete_branch,
            delete_unsaved_branch: raw.delete_unsaved_branch,
            client_request_id: raw.client_request_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeMcpCleanupInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "McpHost")]
    pub host: Option<McpHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub repo: Option<ProjectText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub dry_run: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorktreeMcpCleanupInputRaw {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    host: Option<McpHost>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    repo: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    dry_run: Option<bool>,
}
impl<'de> Deserialize<'de> for WorktreeMcpCleanupInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = WorktreeMcpCleanupInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid input"))?;
        Ok(Self {
            host: raw.host,
            repo: raw.repo,
            dry_run: raw.dry_run,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum WorktreeMcpSetupScriptStatus {
    Known(WorktreeMcpSetupScriptStatusKnown),
    Unknown(WorktreeMcpSetupScriptStatusUnknown),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum WorktreeMcpSetupScriptStatusKnown {
    /// A completed setup script; the output is redacted and bounded like a preparation log.
    Completed {
        script_name: ProjectText,
        #[schemars(range(min = -2147483648, max = 2147483647))]
        exit_code: i32,
        #[serde(with = "worktree_setup_output_tail")]
        #[ts(as = "String")]
        #[schemars(
            with = "String",
            length(max = 6000),
            description = "At most 6000 UTF-16 units, 40 lines and 300 UTF-16 units per line; JSON Schema counts Unicode code points."
        )]
        output_tail: String,
    },
    StartedInBackground {
        script_name: ProjectText,
    },
    Started {
        script_name: ProjectText,
        terminal_id: ProjectText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    NoScript {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        script_name: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        terminal_id: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Skipped {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        script_name: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        terminal_id: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Failed {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        script_name: Option<ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProjectText")]
        terminal_id: Option<ProjectText>,
        detail: String,
    },
}

mod worktree_setup_output_tail {
    use serde::{Deserialize, Deserializer, Serializer};

    fn valid(value: &str) -> bool {
        value.encode_utf16().count() <= 6000
            && value.split('\n').count() <= 40
            && value
                .split('\n')
                .all(|line| line.encode_utf16().count() <= 300)
    }

    pub fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        if !valid(value) {
            return Err(serde::ser::Error::custom("invalid setup output tail"));
        }
        serializer.serialize_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        let value = String::deserialize(deserializer)?;
        if !valid(&value) {
            return Err(serde::de::Error::custom("invalid setup output tail"));
        }
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = setupscript_unknown_schema)]
pub struct WorktreeMcpSetupScriptStatusUnknown {
    #[ts(type = "string & { readonly __unknownSetupScriptStatus: unique symbol }")]
    status: String,
    #[serde(flatten)]
    fields: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for WorktreeMcpSetupScriptStatusUnknown {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let status = value
            .remove("status")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| de::Error::custom("invalid input"))?;
        if matches!(
            status.as_str(),
            "started" | "no-script" | "skipped" | "failed" | "completed" | "started-in-background"
        ) {
            return Err(de::Error::custom("invalid input"));
        }
        Ok(Self {
            status,
            fields: value.into_iter().collect(),
        })
    }
}

fn setupscript_unknown_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert("status".into(), serde_json::json!({"type":"string", "not":{"enum":["started", "no-script", "skipped", "failed", "completed", "started-in-background"]}}));
    }
}

impl<'de> Deserialize<'de> for WorktreeMcpSetupScriptStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            serde_json::Value::deserialize(d).map_err(|_| de::Error::custom("invalid input"))?;
        match value.get("status").and_then(|s| s.as_str()) {
            Some(
                "started"
                | "no-script"
                | "skipped"
                | "failed"
                | "completed"
                | "started-in-background",
            ) => serde_json::from_value(value)
                .map(Self::Known)
                .map_err(|_| de::Error::custom("invalid input")),
            Some(_) => serde_json::from_value(value)
                .map(Self::Unknown)
                .map_err(|_| de::Error::custom("invalid input")),
            None => Err(de::Error::custom("invalid input")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum WorktreeMcpContinuationStatus {
    Known(WorktreeMcpContinuationStatusKnown),
    Unknown(WorktreeMcpContinuationStatusUnknown),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "status",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum WorktreeMcpContinuationStatusKnown {
    Scheduled {
        delivery: WorktreeContinuationDelivery,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Skipped {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "WorktreeContinuationDelivery")]
        delivery: Option<WorktreeContinuationDelivery>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        detail: Option<String>,
    },
    Failed {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "WorktreeContinuationDelivery")]
        delivery: Option<WorktreeContinuationDelivery>,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = continuation_unknown_schema)]
pub struct WorktreeMcpContinuationStatusUnknown {
    #[ts(type = "string & { readonly __unknownContinuationStatus: unique symbol }")]
    status: String,
    #[serde(flatten)]
    fields: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for WorktreeMcpContinuationStatusUnknown {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let status = value
            .remove("status")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| de::Error::custom("invalid input"))?;
        if matches!(status.as_str(), "scheduled" | "skipped" | "failed") {
            return Err(de::Error::custom("invalid input"));
        }
        Ok(Self {
            status,
            fields: value.into_iter().collect(),
        })
    }
}

fn continuation_unknown_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert(
            "status".into(),
            serde_json::json!({"type":"string", "not":{"enum":["scheduled", "skipped", "failed"]}}),
        );
    }
}

impl<'de> Deserialize<'de> for WorktreeMcpContinuationStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            serde_json::Value::deserialize(d).map_err(|_| de::Error::custom("invalid input"))?;
        match value.get("status").and_then(|s| s.as_str()) {
            Some("scheduled" | "skipped" | "failed") => serde_json::from_value(value)
                .map(Self::Known)
                .map_err(|_| de::Error::custom("invalid input")),
            Some(_) => serde_json::from_value(value)
                .map(Self::Unknown)
                .map_err(|_| de::Error::custom("invalid input")),
            None => Err(de::Error::custom("invalid input")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpHandoffResult {
    pub worktree_path: ProjectText,
    pub branch: GitRefName,
    pub base_ref: GitRefName,
    pub started_from_origin: bool,
    pub setup_script: WorktreeMcpSetupScriptStatus,
    pub continuation: WorktreeMcpContinuationStatus,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<crate::WorkspaceNote>")]
    pub note: Option<crate::WorkspaceNote>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub outside_managed_root: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub repository: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub same_repository: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpStatusResult {
    pub attached: bool,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub worktree_path: Option<ProjectText>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<GitRefName>")]
    pub branch: Option<GitRefName>,
    pub project_workspace_root: ProjectText,
    pub default_start_from_origin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpFailure {
    #[serde(rename = "_tag")]
    pub _tag: WorktreeMcpFailureTag,
    pub code: WorktreeMcpFailureCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum WorktreeMcpFailureTag {
    WorktreeMcpFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpBoundThread {
    #[serde(deserialize_with = "read_thread_id")]
    #[schemars(with = "ProjectText")]
    pub thread_id: ThreadId,
    pub title: String,
    pub status: McpThreadStatus,
    pub archived: bool,
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpInventoryEntry {
    pub path: ProjectText,
    pub repository: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub branch: Option<ProjectText>,
    pub main: bool,
    pub missing: bool,
    pub managed: bool,
    pub threads: Vec<WorktreeMcpBoundThread>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<SafeInteger>")]
    pub dirty_count: Option<SafeInteger>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<SafeInteger>")]
    pub ahead_count: Option<SafeInteger>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpInventoryResult {
    pub worktrees: Vec<WorktreeMcpInventoryEntry>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpRemoveResult {
    pub path: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub branch: Option<ProjectText>,
    pub branch_deleted: bool,
    pub notes: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpCleanupEntry {
    pub path: ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub branch: Option<ProjectText>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMcpCleanupResult {
    pub dry_run: bool,
    pub removed: Vec<WorktreeMcpCleanupEntry>,
    pub kept: Vec<WorktreeMcpCleanupEntry>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SafeInteger")]
    pub remaining: Option<SafeInteger>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}
