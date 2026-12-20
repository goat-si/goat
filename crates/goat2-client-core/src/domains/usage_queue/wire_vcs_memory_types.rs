//! Closed-schema parameter and nested wire types for `PAR-11` / `PAR-13` / `PAR-08` builders.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::UsageQueueError;
use super::wire_common::{
    WireMachineRef, deserialize_present_nonnull, validate_trimmed_bounded, validate_u32_from_i64,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WirePullRequestRef {
    pub(super) host: String,
    pub(super) repository: String,
    pub(super) number: i64,
}

impl WirePullRequestRef {
    pub(super) fn validated(self, field: &str) -> Result<Value, UsageQueueError> {
        let valid_host = !self.host.is_empty()
            && self.host.trim() == self.host
            && self.host.len() <= 512
            && !self.host.chars().any(char::is_control)
            && !self.host.contains(['/', '@', '?', '#', '\\']);
        if !valid_host {
            return Err(UsageQueueError::invalid_input(
                format!("{field}.host"),
                "must be a trimmed host (1..=512 bytes) without control chars or /@?#\\",
            ));
        }
        let valid_repo = self.repository.len() <= 2048
            && !self.repository.chars().any(char::is_control)
            && self.repository.split('/').count() >= 2
            && self
                .repository
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != ".." && part == part.trim());
        if !valid_repo {
            return Err(UsageQueueError::invalid_input(
                format!("{field}.repository"),
                "must be owner/repo (<= 2048 bytes, >= 2 trimmed non-traversal segments)",
            ));
        }
        let number = validate_u32_from_i64(self.number, &format!("{field}.number"), 1)?;
        Ok(json!({ "host": self.host, "repository": self.repository, "number": number }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireGitCwdOnlyIntent {
    LocalDraft,
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum WireGitPreparePrMode {
    Local,
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(super) enum WireGitPrReference {
    Text(String),
    Number(i64),
    Ref(WirePullRequestRef),
}

impl WireGitPrReference {
    pub(super) fn validated(self) -> Result<Value, UsageQueueError> {
        match self {
            Self::Text(t) => Ok(json!(validate_trimmed_bounded(
                &t,
                "reference",
                1,
                512,
                false
            )?)),
            Self::Number(n) => Ok(json!(validate_u32_from_i64(n, "reference", 1)?)),
            Self::Ref(r) => r.validated("reference"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum WirePrChangeType {
    #[serde(rename = "change")]
    Change,
    #[serde(rename = "rename-pure")]
    RenamePure,
    #[serde(rename = "rename-changed")]
    RenameChanged,
    #[serde(rename = "new")]
    New,
    #[serde(rename = "deleted")]
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WirePublishVisibility {
    Private,
    Public,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WirePublishProtocol {
    Auto,
    Ssh,
    Https,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum WireWorkspaceTextEncoding {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "unsupported")]
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum WireWorkspaceLineEnding {
    Lf,
    Crlf,
    Cr,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WireWorkspaceTextFormat {
    pub(super) encoding: WireWorkspaceTextEncoding,
    pub(super) bom: bool,
    pub(super) line_ending: WireWorkspaceLineEnding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireMemoryScope {
    User,
    Project,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireMemoryHistoryRunKind {
    Extraction,
    Dreaming,
    Edit,
    Remove,
    Revert,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct GitDeleteBranchParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) cwd: String,
    pub(super) branch: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) force: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) cwd_only_intent: Option<WireGitCwdOnlyIntent>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct GitPreparePrThreadParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) cwd: String,
    pub(super) reference: WireGitPrReference,
    pub(super) mode: WireGitPreparePrMode,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PrDiffFileContentsParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) cwd: String,
    pub(super) pull_request: WirePullRequestRef,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) commit: Option<String>,
    pub(super) change_type: WirePrChangeType,
    pub(super) old_path: String,
    pub(super) new_path: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct VcsRefreshUpstreamParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) cwd: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) include_pr: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) include_branch_changes: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct VcsCommitsParams {
    pub(super) req_id: String,
    pub(super) thread_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) run_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct VcsPatchParams {
    pub(super) req_id: String,
    pub(super) thread_id: String,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) paths: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) ignore_whitespace: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WorkspaceGitStatusParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) cwd: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SearchContentsInputParams {
    pub(super) cwd: String,
    pub(super) query: String,
    pub(super) limit: i64,
    pub(super) case_sensitive: bool,
    pub(super) whole_word: bool,
    pub(super) use_regex: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WorkspaceSearchContentsParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) input: SearchContentsInputParams,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WorkspaceWriteFileParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) cwd: String,
    pub(super) thread_id: String,
    pub(super) relative_path: String,
    pub(super) contents: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) expected_version: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) text_format: Option<WireWorkspaceTextFormat>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BrowseDirectoryParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) partial_path: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) cwd: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ForgeProvidersParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) cwd: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PublishRepositoryParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) cwd: String,
    pub(super) provider: String,
    pub(super) repository: String,
    pub(super) expected_account: String,
    pub(super) visibility: WirePublishVisibility,
    pub(super) remote_name: String,
    pub(super) protocol: WirePublishProtocol,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) cwd_only_intent: Option<WireGitCwdOnlyIntent>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MemorySearchParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) query: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) scope: Option<WireMemoryScope>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) project_key: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) limit: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MemoryEffectivePromptParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) bot_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MemoryExternalSourcesParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MemoryListHistoryRunsParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) limit: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) kind: Option<WireMemoryHistoryRunKind>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}
