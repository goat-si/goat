//! Host-private DTOs for the helper protocol. Raw validation precedes deserialization so that
//! absent optional fields differ from null, and nullable required fields cannot be omitted.
//! Adapted from v1 pullRequest.ts:87-122,339-346,645-689 and sourceControl.ts:115-166
//! at 25cd07b7ba54d311791dc9ecbb012c6f181357a0.

use goat2_contracts::{PullRequestActor, PullRequestSummary};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ForgeError, PullRequestRef};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_queue: Option<Box<goat2_contracts::PullRequestMergeQueue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maintainer_can_modify: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_edit_maintainer_edits: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closing_issues: Option<Box<goat2_contracts::PullRequestClosingIssues>>,
    pub summary: PullRequestSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_state_status: Option<MergeStateStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind_by: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_queue_removal: Option<Box<goat2_contracts::PullRequestMergeQueueRemoval>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewers: Option<Vec<PullRequestActor>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<PullRequestCheck>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_capabilities: Option<MergeCapabilities>,
}

/// Extended helper response, kept separate so legacy detail struct literals remain valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestDetailEnvelope {
    #[serde(flatten)]
    pub detail: PullRequestDetail,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<PullRequestActor>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<goat2_contracts::PullRequestMilestoneDetail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_contexts: Option<Box<Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_policy: Option<Box<goat2_contracts::RequiredCheckPolicy>>,
}
/// GitHub's mergeStateStatus. One byte, so the cached ForgeRead::Detail stays near the other
/// variants; a value GitHub adds later reads as Unknown, which the panel never treats as mergeable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeStateStatus {
    Behind,
    Blocked,
    Clean,
    Dirty,
    Draft,
    HasHooks,
    Unknown,
    Unstable,
}

impl MergeStateStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Behind => "BEHIND",
            Self::Blocked => "BLOCKED",
            Self::Clean => "CLEAN",
            Self::Dirty => "DIRTY",
            Self::Draft => "DRAFT",
            Self::HasHooks => "HAS_HOOKS",
            Self::Unknown => "UNKNOWN",
            Self::Unstable => "UNSTABLE",
        }
    }

    fn parse(value: &str) -> Self {
        match value.to_ascii_uppercase().as_str() {
            "BEHIND" => Self::Behind,
            "BLOCKED" => Self::Blocked,
            "CLEAN" => Self::Clean,
            "DIRTY" => Self::Dirty,
            "DRAFT" => Self::Draft,
            "HAS_HOOKS" => Self::HasHooks,
            "UNSTABLE" => Self::Unstable,
            _ => Self::Unknown,
        }
    }
}

impl Serialize for MergeStateStatus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MergeStateStatus {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::parse(&String::deserialize(deserializer)?))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestCheck {
    pub name: String,
    pub status: String,
    pub description: Option<String>,
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<bool>,
}
/// A cheap watch fingerprint of one pull request (GitHub only, `pr.watch_fingerprints`): `status`
/// changes with state, mergeability, head and check counts, `remarks` with comments, reviews and
/// review threads. Both are opaque digests scoped to the credential that read them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PullRequestWatchFingerprint {
    pub status: String,
    pub remarks: String,
    /// Follows the pull request's `updatedAt` (title, labels, reviews): linked PR summaries.
    pub updated: String,
}
/// What [`pull_request_watch_fingerprints`] learned about one pull request.
///
/// [`pull_request_watch_fingerprints`]: super::host::ForgeHost::pull_request_watch_fingerprints
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchFingerprintRead {
    /// The forge offers no fingerprint (not GitHub, or no usable credential): read as before.
    NotOffered,
    /// GitHub gave no usable answer this time (null alias, failed batch, rotated credential).
    Missing,
    Found(PullRequestWatchFingerprint),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestActivity {
    pub comments: Vec<PullRequestRemark>,
    pub comments_truncated: bool,
    pub review_threads_truncated: bool,
    pub viewer: String,
    pub check_runs: Vec<PullRequestCheckRun>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestCheckRun {
    pub id: String,
    pub name: String,
    pub author: Option<String>,
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub url: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestRemark {
    pub id: String,
    pub kind: String,
    pub author: Option<PullRequestActor>,
    pub body: String,
    pub created_at: String,
    pub edited_at: Option<String>,
    pub url: Option<String>,
    pub path: Option<String>,
    pub review_state: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCapabilities {
    pub merge: bool,
    pub squash: bool,
    pub rebase: bool,
    #[serde(rename = "fast-forward", skip_serializing_if = "Option::is_none")]
    pub fast_forward: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForgeProviderStatus {
    pub kind: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    pub status: String,
    pub version: Option<String>,
    pub install_hint: String,
    pub detail: Option<String>,
    pub auth: ProviderAuth,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_diagnostics: Option<goat2_contracts::ForgeTokenDiagnostics>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAuth {
    pub status: String,
    pub account: Option<String>,
    pub host: Option<String>,
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<ProviderAccount>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAccount {
    pub host: String,
    pub account: String,
    pub active: bool,
    pub authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment_variable: Option<String>,
}

fn object(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.keys().all(|k| fields.contains(&k.as_str())))
}
fn optional(value: &Value, key: &str, check: impl FnOnce(&Value) -> bool) -> bool {
    value.get(key).is_none_or(check)
}
fn nullable(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.is_null() || v.is_string())
}
fn trimmed(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| !s.is_empty() && s.trim() == s)
}
fn actor(value: &Value) -> bool {
    object(value, &["login", "name", "avatarUrl", "isBot"])
        && value.get("login").is_some_and(Value::is_string)
        && nullable(value.get("name"))
        && nullable(value.get("avatarUrl"))
        && optional(value, "isBot", Value::is_boolean)
}
fn check(value: &Value) -> bool {
    object(
        value,
        &[
            "name",
            "status",
            "description",
            "url",
            "required",
            "placeholder",
        ],
    ) && value.get("name").is_some_and(trimmed)
        && value
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| {
                [
                    "pending",
                    "action-required",
                    "success",
                    "failure",
                    "skipped",
                    "neutral",
                    "cancelled",
                ]
                .contains(&s)
            })
        && nullable(value.get("description"))
        && nullable(value.get("url"))
        && optional(value, "required", Value::is_boolean)
        && optional(value, "placeholder", Value::is_boolean)
}
fn merge(value: &Value) -> bool {
    object(value, &["merge", "squash", "rebase", "fast-forward"])
        && ["merge", "squash", "rebase"]
            .iter()
            .all(|k| value.get(*k).is_some_and(Value::is_boolean))
        && optional(value, "fast-forward", Value::is_boolean)
}
fn array(value: &Value, check: impl Fn(&Value) -> bool) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(check))
}

pub(super) fn validate_activity(value: Value) -> Result<PullRequestActivity, ForgeError> {
    fn check_run(value: &Value) -> bool {
        object(
            value,
            &[
                "id",
                "name",
                "author",
                "status",
                "conclusion",
                "startedAt",
                "completedAt",
                "url",
            ],
        ) && ["id", "name", "status"]
            .iter()
            .all(|k| value.get(*k).is_some_and(trimmed))
            && ["author", "conclusion", "startedAt", "completedAt", "url"]
                .iter()
                .all(|k| nullable(value.get(*k)))
    }
    fn remark(value: &Value) -> bool {
        object(
            value,
            &[
                "id",
                "kind",
                "author",
                "body",
                "createdAt",
                "editedAt",
                "url",
                "path",
                "reviewState",
            ],
        ) && value.get("id").is_some_and(trimmed)
            && value
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|s| ["issue-comment", "review-comment", "review"].contains(&s))
            && value.get("author").is_some_and(|v| v.is_null() || actor(v))
            && value.get("body").is_some_and(Value::is_string)
            && value.get("createdAt").is_some_and(trimmed)
            && ["editedAt", "url", "path", "reviewState"]
                .iter()
                .all(|k| nullable(value.get(*k)))
    }
    if !object(
        &value,
        &[
            "comments",
            "commentsTruncated",
            "reviewThreadsTruncated",
            "viewer",
            "checkRuns",
        ],
    ) || !value.get("comments").is_some_and(|v| array(v, remark))
        || !["commentsTruncated", "reviewThreadsTruncated"]
            .iter()
            .all(|k| value.get(*k).is_some_and(Value::is_boolean))
        || !value.get("viewer").is_some_and(trimmed)
        || !value.get("checkRuns").is_some_and(|v| array(v, check_run))
    {
        return Err(ForgeError::Transport);
    }
    serde_json::from_value(value).map_err(|_| ForgeError::Transport)
}

pub(super) fn validate_detail(
    mut value: Value,
    request: &PullRequestRef,
) -> Result<PullRequestDetailEnvelope, ForgeError> {
    if !object(
        &value,
        &[
            "summary",
            "maintainerCanModify",
            "canEditMaintainerEdits",
            "closingIssues",
            "body",
            "headSha",
            "reviewers",
            "assignees",
            "milestone",
            "checks",
            "mergeCapabilities",
            "mergeStateStatus",
            "behindBy",
            "mergeQueueRemoval",
            "mergeQueue",
            "requiredContexts",
            "requiredPolicy",
        ],
    ) || !optional(&value, "closingIssues", |v| {
        object(v, &["totalCount", "issues"])
            && v.get("totalCount")
                .and_then(Value::as_u64)
                .is_some_and(|n| u32::try_from(n).is_ok())
            && v.get("issues")
                .and_then(Value::as_array)
                .is_some_and(|issues| {
                    issues.len() <= 10
                        && v.get("totalCount")
                            .and_then(Value::as_u64)
                            .is_some_and(|n| n >= issues.len() as u64)
                        && issues.iter().all(|issue| {
                            object(issue, &["number", "title", "state", "url", "repository"])
                                && issue
                                    .get("number")
                                    .and_then(Value::as_u64)
                                    .is_some_and(|n| n > 0 && u32::try_from(n).is_ok())
                                && issue.get("title").is_some_and(Value::is_string)
                                && issue
                                    .get("state")
                                    .and_then(Value::as_str)
                                    .is_some_and(|state| ["open", "closed"].contains(&state))
                                && issue.get("url").is_some_and(trimmed)
                                && issue.get("repository").is_some_and(trimmed)
                        })
                })
    }) || !optional(&value, "mergeQueue", |v| {
        object(v, &["enabled", "autoMergeAllowed", "entryState"])
            && v.get("enabled").is_some_and(Value::is_boolean)
            && v.get("autoMergeAllowed").is_some_and(Value::is_boolean)
            && v.get("entryState")
                .is_some_and(|state| state.is_null() || trimmed(state))
    }) || !optional(&value, "requiredPolicy", |v| {
        let name = |value: &Value| {
            value.as_str().is_some_and(|s| {
                !s.is_empty() && s.trim() == s && s.len() <= 256 && !s.chars().any(char::is_control)
            })
        };
        let app = |value: &Value| {
            value
                .as_u64()
                .is_some_and(|n| n > 0 && u32::try_from(n).is_ok())
        };
        object(v, &["state", "contexts", "checkApps"])
            && v.get("state")
                .and_then(Value::as_str)
                .is_some_and(|s| ["complete", "incomplete", "unknown"].contains(&s))
            && v.get("contexts")
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    items.len() <= 100
                        && items.iter().all(|item| {
                            object(item, &["name", "appId"])
                                && item.get("name").is_some_and(name)
                                && item.get("appId").is_some_and(|id| id.is_null() || app(id))
                        })
                })
            && v.get("checkApps")
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    items.len() <= 100
                        && items.iter().all(|item| {
                            object(item, &["name", "url", "appId"])
                                && item.get("name").is_some_and(name)
                                && item.get("url").is_some_and(|url| {
                                    url.is_null()
                                        || url
                                            .as_str()
                                            .is_some_and(|s| !s.is_empty() && s.len() <= 4096)
                                })
                                && item.get("appId").is_some_and(app)
                        })
                })
    }) || !optional(&value, "requiredContexts", |v| {
        v.as_array().is_some_and(|items| {
            items.len() <= 100
                && items.iter().all(|item| {
                    item.as_str().is_some_and(|name| {
                        !name.is_empty()
                            && name.trim() == name
                            && name.len() <= 256
                            && !name.chars().any(char::is_control)
                    })
                })
        })
    }) || !optional(&value, "maintainerCanModify", Value::is_boolean)
        || !optional(&value, "canEditMaintainerEdits", Value::is_boolean)
        || !optional(&value, "body", Value::is_string)
        || !optional(&value, "headSha", trimmed)
        || !optional(&value, "reviewers", |v| array(v, actor))
        || !optional(&value, "assignees", |v| array(v, actor))
        || !optional(&value, "milestone", |v| {
            serde_json::from_value::<goat2_contracts::PullRequestMilestoneDetail>(v.clone()).is_ok()
        })
        || !optional(&value, "checks", |v| array(v, check))
        || !optional(&value, "mergeCapabilities", merge)
        || !optional(&value, "mergeStateStatus", Value::is_string)
        || !optional(&value, "behindBy", |v| {
            v.as_u64().is_some_and(|n| u32::try_from(n).is_ok())
        })
        || !optional(&value, "mergeQueueRemoval", |v| {
            object(v, &["id", "removedAt", "reason"])
                && v.get("id").is_some_and(trimmed)
                && v.get("removedAt").is_some_and(trimmed)
                && v.get("reason")
                    .is_some_and(|v| v.is_null() || v.is_string())
        })
    {
        return Err(ForgeError::Transport);
    }
    validate_summary(
        value.get("summary").cloned().ok_or(ForgeError::Transport)?,
        request,
    )?;
    let assignees = value
        .as_object_mut()
        .and_then(|object| object.remove("assignees"))
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| ForgeError::Transport)?;
    let milestone = value
        .as_object_mut()
        .and_then(|object| object.remove("milestone"))
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| ForgeError::Transport)?;
    let required_contexts = value
        .as_object_mut()
        .and_then(|object| object.remove("requiredContexts"))
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| ForgeError::Transport)?;
    let required_policy = value
        .as_object_mut()
        .and_then(|object| object.remove("requiredPolicy"))
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| ForgeError::Transport)?;
    let detail = serde_json::from_value(value).map_err(|_| ForgeError::Transport)?;
    Ok(PullRequestDetailEnvelope {
        detail,
        assignees,
        milestone,
        required_contexts,
        required_policy,
    })
}
fn account(value: &Value) -> bool {
    object(
        value,
        &[
            "host",
            "account",
            "active",
            "authenticated",
            "error",
            "environmentVariable",
        ],
    ) && ["host", "account"]
        .iter()
        .all(|k| value.get(*k).is_some_and(trimmed))
        && ["active", "authenticated"]
            .iter()
            .all(|k| value.get(*k).is_some_and(Value::is_boolean))
        && optional(value, "error", trimmed)
        && optional(value, "environmentVariable", trimmed)
}
fn auth(value: &Value) -> bool {
    if !object(value, &["status", "account", "host", "detail", "accounts"])
        || !value
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| ["authenticated", "unauthenticated", "unknown"].contains(&s))
        || !["account", "host"]
            .iter()
            .all(|k| value.get(*k).is_some_and(|v| v.is_null() || trimmed(v)))
        || !nullable(value.get("detail"))
        || !optional(value, "accounts", |v| array(v, account))
    {
        return false;
    }
    value.get("status").and_then(Value::as_str) != Some("unknown")
        || (value.get("account").is_some_and(Value::is_null)
            && value
                .get("accounts")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)))
}
fn provider(value: &Value) -> bool {
    let kind = value.get("kind").and_then(Value::as_str);
    object(
        value,
        &[
            "kind",
            "label",
            "executable",
            "status",
            "version",
            "installHint",
            "detail",
            "auth",
            "tokenDiagnostics",
        ],
    ) && optional(value, "tokenDiagnostics", |d| {
        kind == Some("github")
            && value
                .get("auth")
                .and_then(|auth| auth.get("status"))
                .and_then(Value::as_str)
                == Some("authenticated")
            && object(d, &["kind", "missingScopes"])
            && d.get("kind")
                .and_then(Value::as_str)
                .is_some_and(|k| ["classic", "fine-grained", "github-app", "unknown"].contains(&k))
            && optional(d, "missingScopes", |scopes| {
                d.get("kind").and_then(Value::as_str) == Some("classic")
                    && scopes.as_array().is_some_and(|items| {
                        items.len() <= 3
                            && items.iter().all(|item| {
                                item.as_str()
                                    .is_some_and(|s| ["repo", "read:org", "workflow"].contains(&s))
                            })
                            && items
                                .iter()
                                .enumerate()
                                .all(|(i, item)| !items[..i].contains(item))
                    })
            })
    }) && kind.is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 512
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
    }) && ["label", "installHint"]
        .iter()
        .all(|k| value.get(*k).is_some_and(trimmed))
        && optional(value, "executable", trimmed)
        && value
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| ["available", "missing"].contains(&s))
        && nullable(value.get("version"))
        && nullable(value.get("detail"))
        && value.get("auth").is_some_and(auth)
}
pub(super) fn validate_providers(value: Value) -> Result<Vec<ForgeProviderStatus>, ForgeError> {
    if !array(&value, provider) {
        return Err(ForgeError::Transport);
    }
    serde_json::from_value(value).map_err(|_| ForgeError::Transport)
}

impl From<PullRequestCheck> for goat2_contracts::PullRequestCheck {
    fn from(value: PullRequestCheck) -> Self {
        let status = match value.status.as_str() {
            "pending" => goat2_contracts::PullRequestCheckStatus::Pending,
            "action-required" => goat2_contracts::PullRequestCheckStatus::ActionRequired,
            "success" => goat2_contracts::PullRequestCheckStatus::Success,
            "failure" => goat2_contracts::PullRequestCheckStatus::Failure,
            "skipped" => goat2_contracts::PullRequestCheckStatus::Skipped,
            "neutral" => goat2_contracts::PullRequestCheckStatus::Neutral,
            "cancelled" => goat2_contracts::PullRequestCheckStatus::Cancelled,
            _ => goat2_contracts::PullRequestCheckStatus::Unknown(value.status),
        };
        Self {
            name: value.name,
            status,
            description: value.description,
            url: value.url,
            required: value.required,
            placeholder: value.placeholder,
        }
    }
}
impl From<MergeCapabilities> for goat2_contracts::MergeCapabilities {
    fn from(value: MergeCapabilities) -> Self {
        Self {
            merge: value.merge,
            squash: value.squash,
            rebase: value.rebase,
            fast_forward: value.fast_forward,
        }
    }
}
impl From<PullRequestDetail> for goat2_contracts::PullRequestDetail {
    fn from(value: PullRequestDetail) -> Self {
        Self {
            merge_queue: value.merge_queue,
            summary: value.summary,
            maintainer_can_modify: value.maintainer_can_modify,
            can_edit_maintainer_edits: value.can_edit_maintainer_edits,
            merge_state_status: value
                .merge_state_status
                .map(|status| status.as_str().to_owned()),
            behind_by: value.behind_by,
            merge_queue_removal: value.merge_queue_removal.map(|removal| *removal),
            closing_issues: value.closing_issues,
            body: value.body,
            head_sha: value.head_sha,
            reviewers: value.reviewers,
            assignees: None,
            milestone: None,
            required_contexts: None,
            required_policy: None,
            checks: value
                .checks
                .map(|items| items.into_iter().map(Into::into).collect()),
            merge_capabilities: value.merge_capabilities.map(Into::into),
        }
    }
}
impl From<PullRequestDetailEnvelope> for goat2_contracts::PullRequestDetail {
    fn from(value: PullRequestDetailEnvelope) -> Self {
        let mut detail: Self = value.detail.into();
        detail.assignees = value.assignees;
        detail.milestone = value.milestone;
        detail.required_contexts = value.required_contexts;
        detail.required_policy = value.required_policy;
        detail
    }
}
impl From<ProviderAccount> for goat2_contracts::ProviderAccount {
    fn from(value: ProviderAccount) -> Self {
        Self {
            host: value.host,
            account: value.account,
            active: value.active,
            authenticated: value.authenticated,
            error: value.error,
            environment_variable: value.environment_variable,
        }
    }
}
impl From<ProviderAuth> for goat2_contracts::ProviderAuth {
    fn from(value: ProviderAuth) -> Self {
        let status = match value.status.as_str() {
            "authenticated" => goat2_contracts::ForgeAuthStatus::Authenticated,
            "unauthenticated" => goat2_contracts::ForgeAuthStatus::Unauthenticated,
            "unknown" => goat2_contracts::ForgeAuthStatus::KnownUnknown,
            _ => goat2_contracts::ForgeAuthStatus::Unknown(value.status),
        };
        Self {
            status,
            account: value.account,
            host: value.host,
            detail: value.detail,
            accounts: value
                .accounts
                .map(|items| items.into_iter().map(Into::into).collect()),
        }
    }
}
impl From<ForgeProviderStatus> for goat2_contracts::ForgeProviderStatus {
    fn from(value: ForgeProviderStatus) -> Self {
        let status = match value.status.as_str() {
            "available" => goat2_contracts::ForgeDiscoveryStatus::Available,
            "missing" => goat2_contracts::ForgeDiscoveryStatus::Missing,
            _ => goat2_contracts::ForgeDiscoveryStatus::Unknown(value.status),
        };
        Self {
            kind: value.kind,
            label: value.label,
            executable: value.executable,
            status,
            version: value.version,
            install_hint: value.install_hint,
            detail: value.detail,
            auth: value.auth.into(),
            publish_auth: None,
            token_diagnostics: value.token_diagnostics,
        }
    }
}
impl From<PullRequestRef> for goat2_contracts::PullRequestRef {
    fn from(value: PullRequestRef) -> Self {
        Self {
            host: value.host,
            repository: value.repository,
            number: value.number,
        }
    }
}

#[cfg(test)]
#[path = "protocol_public_conversion_tests.rs"]
mod public_conversion_tests;

/// The closed check of a pull request summary answer: only known fields, bounded values, and the
/// same host, repository and number the request named.
pub(in crate::forge) fn validate_summary(
    value: Value,
    request: &PullRequestRef,
) -> Result<PullRequestSummary, ForgeError> {
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    const FIELDS: &[&str] = &[
        "host",
        "repository",
        "number",
        "url",
        "state",
        "title",
        "headBranch",
        "baseBranch",
        "isDraft",
        "updatedAt",
        "syncedAt",
        "author",
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "rebaseRequired",
        "labels",
        "viewerReviewRequested",
        "mergedAt",
        "closedAt",
    ];
    if object.keys().any(|key| !FIELDS.contains(&key.as_str())) {
        return Err(ForgeError::Transport);
    }
    if let Some(labels) = object.get("labels") {
        let valid = labels.as_array().is_some_and(|items| {
            items.len() <= 20
                && items.iter().all(|item| {
                    item.as_object().is_some_and(|label| {
                        label.len() == 2
                            && label
                                .get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|name| {
                                    !name.is_empty()
                                        && name == name.trim()
                                        && name.len() <= 512
                                        && !name.chars().any(char::is_control)
                                })
                            && label.get("color").is_some_and(|color| {
                                color.is_null()
                                    || color.as_str().is_some_and(|color| {
                                        color.len() == 6
                                            && color.bytes().all(|b| b.is_ascii_hexdigit())
                                    })
                            })
                    })
                })
        });
        if !valid {
            return Err(ForgeError::Transport);
        }
    }
    for key in [
        "host",
        "repository",
        "url",
        "state",
        "title",
        "headBranch",
        "baseBranch",
        "syncedAt",
    ] {
        if !object.get(key).is_some_and(Value::is_string) {
            return Err(ForgeError::Transport);
        }
    }
    if !["host", "repository"].iter().all(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    }) || !object.get("isDraft").is_some_and(Value::is_boolean)
        || !object
            .get("updatedAt")
            .is_some_and(|v| v.is_null() || v.is_string())
        || object
            .get("number")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0 && *n <= u32::MAX as u64)
            .is_none()
    {
        return Err(ForgeError::Transport);
    }
    for key in ["additions", "deletions", "changedFiles"] {
        if object
            .get(key)
            .is_some_and(|v| v.as_u64().is_none_or(|n| n > u32::MAX as u64))
        {
            return Err(ForgeError::Transport);
        }
    }
    for key in ["reviewDecision", "checksState", "mergeability"] {
        if object.get(key).is_some_and(|v| !v.is_string()) {
            return Err(ForgeError::Transport);
        }
    }
    if object
        .get("rebaseRequired")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(ForgeError::Transport);
    }
    if object
        .get("viewerReviewRequested")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(ForgeError::Transport);
    }
    for key in ["mergedAt", "closedAt"] {
        if object
            .get(key)
            .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
        {
            return Err(ForgeError::Transport);
        }
    }
    if let Some(author) = object.get("author") {
        let author = author.as_object().ok_or(ForgeError::Transport)?;
        if author
            .keys()
            .any(|key| !["login", "name", "avatarUrl", "isBot"].contains(&key.as_str()))
            || !author.get("login").is_some_and(Value::is_string)
            || !["name", "avatarUrl"].iter().all(|key| {
                author
                    .get(*key)
                    .is_some_and(|v| v.is_null() || v.is_string())
            })
            || author.get("isBot").is_some_and(|v| !v.is_boolean())
        {
            return Err(ForgeError::Transport);
        }
    }
    let summary: PullRequestSummary =
        serde_json::from_value(value).map_err(|_| ForgeError::Transport)?;
    if summary.host != request.host
        || summary.repository != request.repository
        || summary.number != request.number
    {
        return Err(ForgeError::Transport);
    }
    Ok(summary)
}
