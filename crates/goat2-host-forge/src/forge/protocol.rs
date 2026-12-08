//! Host-private DTOs for the helper protocol. Raw validation precedes deserialization so that
//! absent optional fields differ from null, and nullable required fields cannot be omitted.
//! Adapted from v1 pullRequest.ts:87-122,339-346,645-689 and sourceControl.ts:115-166
//! at 25cd07b7ba54d311791dc9ecbb012c6f181357a0.

use goat2_contracts::{PullRequestActor, PullRequestSummary};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ForgeError, PullRequestRef, helper::validate_summary};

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
mod public_conversion_tests {
    use super::*;

    #[test]
    fn required_contexts_are_validated_and_preserved() {
        let mut detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 7712u32.try_into().unwrap(),
        };
        detail["requiredContexts"] = serde_json::json!(["build", "lint"]);
        let value: goat2_contracts::PullRequestDetail =
            validate_detail(detail.clone(), &request).unwrap().into();
        assert_eq!(serde_json::to_value(value).unwrap(), detail);
        for bad in [
            serde_json::json!(null),
            serde_json::json!([""]),
            serde_json::json!([42]),
            serde_json::json!(vec!["x"; 101]),
        ] {
            detail["requiredContexts"] = bad;
            assert!(validate_detail(detail.clone(), &request).is_err());
        }
    }

    #[test]
    fn detail_milestone_distinguishes_missing_from_cleared() {
        let detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: std::num::NonZeroU32::new(7712).unwrap(),
        };
        for milestone in [
            serde_json::json!({"current":null}),
            serde_json::json!({"current":{"number":1,"title":"v1","description":null,"dueOn":null}}),
        ] {
            let mut input = detail.clone();
            input["milestone"] = milestone;
            let public: goat2_contracts::PullRequestDetail =
                validate_detail(input.clone(), &request).unwrap().into();
            assert_eq!(serde_json::to_value(public).unwrap(), input);
        }
        for invalid in [
            serde_json::json!(null),
            serde_json::json!({}),
            serde_json::json!({"current":null,"extra":1}),
        ] {
            let mut input = detail.clone();
            input["milestone"] = invalid;
            assert!(validate_detail(input, &request).is_err());
        }
    }

    #[test]
    fn required_policy_is_closed_bounded_and_preserved() {
        let mut detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 7712u32.try_into().unwrap(),
        };
        let value: goat2_contracts::PullRequestDetail =
            validate_detail(detail.clone(), &request).unwrap().into();
        assert_eq!(serde_json::to_value(value).unwrap(), detail);
        for bad in [
            serde_json::json!(null),
            serde_json::json!({"state":"complete","contexts":[{"name":"ci"}],"checkApps":[]}),
            serde_json::json!({"state":"other","contexts":[],"checkApps":[]}),
            serde_json::json!({"state":"complete","contexts":[],"checkApps":[{"name":"ci","url":null,"appId":0}]}),
        ] {
            detail["requiredPolicy"] = bad;
            assert!(validate_detail(detail.clone(), &request).is_err());
        }
    }

    #[test]
    fn detail_assignees_are_validated_and_preserved_without_changing_legacy_dto() {
        let detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: std::num::NonZeroU32::new(7712).unwrap(),
        };
        for assignees in [
            None,
            Some(serde_json::json!([])),
            Some(serde_json::json!([
                {"login":"octo", "name":null, "avatarUrl":null, "isBot":true}
            ])),
        ] {
            let mut input = detail.clone();
            if let Some(assignees) = &assignees {
                input["assignees"] = assignees.clone();
            }
            let envelope = validate_detail(input.clone(), &request).unwrap();
            assert_eq!(serde_json::to_value(&envelope).unwrap(), input);
            let public: goat2_contracts::PullRequestDetail = envelope.into();
            assert_eq!(serde_json::to_value(public).unwrap(), input);
        }
        for invalid in [
            serde_json::json!(null),
            serde_json::json!([{}]),
            serde_json::json!("octo"),
        ] {
            let mut input = detail.clone();
            input["assignees"] = invalid;
            assert!(matches!(
                validate_detail(input, &request),
                Err(ForgeError::Transport)
            ));
        }
        let mut unknown = detail;
        unknown["unexpected"] = serde_json::json!(true);
        assert!(matches!(
            validate_detail(unknown, &request),
            Err(ForgeError::Transport)
        ));
    }
    #[test]
    fn maintainer_edits_are_validated_on_detail() {
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 7712.try_into().unwrap(),
        };
        let mut detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        detail["maintainerCanModify"] = serde_json::json!(false);
        detail["canEditMaintainerEdits"] = serde_json::json!(true);
        assert!(validate_detail(detail.clone(), &request).is_ok());
        detail["canEditMaintainerEdits"] = serde_json::json!(null);
        assert!(validate_detail(detail, &request).is_err());
    }
    #[test]
    fn merge_state_survives_detail_wire() {
        let mut detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        detail["mergeStateStatus"] = serde_json::json!("FUTURE_STATE");
        detail["behindBy"] = serde_json::json!(3);
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 7712u32.try_into().unwrap(),
        };
        let private = validate_detail(detail.clone(), &request).unwrap();
        let public: goat2_contracts::PullRequestDetail = private.into();
        // A state GitHub adds later is never shown as mergeable: it reaches the panel as UNKNOWN.
        detail["mergeStateStatus"] = serde_json::json!("UNKNOWN");
        assert_eq!(serde_json::to_value(public).unwrap(), detail);
        detail["mergeStateStatus"] = serde_json::json!("blocked");
        let private = validate_detail(detail.clone(), &request).unwrap();
        assert_eq!(
            private.detail.merge_state_status,
            Some(MergeStateStatus::Blocked)
        );
        for invalid in [
            serde_json::json!(null),
            serde_json::json!(-1),
            serde_json::json!(4294967296u64),
        ] {
            detail["behindBy"] = invalid;
            assert!(validate_detail(detail.clone(), &request).is_err());
        }
        detail.as_object_mut().unwrap().remove("behindBy");
        detail["mergeStateStatus"] = Value::Null;
        assert!(validate_detail(detail, &request).is_err());
    }
    #[test]
    fn closing_issue_storage_is_one_pointer() {
        assert_eq!(
            std::mem::size_of::<Option<Box<goat2_contracts::PullRequestClosingIssues>>>(),
            std::mem::size_of::<usize>()
        );
        println!(
            "detail={} ForgeRead={} closingIssues={}",
            std::mem::size_of::<PullRequestDetail>(),
            std::mem::size_of::<super::super::ForgeRead>(),
            std::mem::size_of::<Option<Box<goat2_contracts::PullRequestClosingIssues>>>()
        );
    }
    #[test]
    fn closing_issues_are_bounded_and_validate_their_fields() {
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: 7712.try_into().unwrap(),
        };
        let mut detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        assert!(validate_detail(detail.clone(), &request).is_ok());
        detail["closingIssues"] = serde_json::json!({"totalCount": 12, "issues": [{"number": 5, "title": "Fix", "state": "closed", "url": "https://github.com/other/repo/issues/5", "repository": "other/repo"}]});
        let result = validate_detail(detail.clone(), &request).unwrap();
        assert_eq!(
            result.detail.closing_issues.unwrap().issues[0].repository,
            "other/repo"
        );
        for bad in [
            serde_json::json!(null),
            serde_json::json!({"totalCount": 0, "issues": [{"number": 0}]}),
            serde_json::json!({"totalCount": 1, "issues": [{"number": 1, "title":"x", "state":"unknown", "url":"x", "repository":"a/b"}]}),
            serde_json::json!({"totalCount": 0, "issues": [], "extra":true}),
        ] {
            detail["closingIssues"] = bad;
            assert!(validate_detail(detail.clone(), &request).is_err());
        }
    }
    #[test]
    fn activity_author_bot_type_survives_wire_validation() {
        let activity = validate_activity(serde_json::json!({
            "comments": [{"id":"IC_fixture", "kind":"issue-comment",
                "author":{"login":"automation", "name":null, "avatarUrl":null, "isBot":true},
                "body":"automated review", "createdAt":"2026-01-01T00:00:00Z",
                "editedAt":null, "url":null, "path":null, "reviewState":null}],
            "commentsTruncated":false, "reviewThreadsTruncated":false,
            "viewer":"agent", "checkRuns":[]
        }))
        .unwrap();
        assert_eq!(
            activity.comments[0].author.as_ref().unwrap().is_bot,
            Some(true)
        );
    }
    #[test]
    fn provider_scope_diagnostics_are_bounded_and_pass_through() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/forge_provider_status/full.json"
        ))
        .unwrap();
        let validated = validate_providers(serde_json::json!([fixture.clone()])).unwrap();
        let public: goat2_contracts::ForgeProviderStatus =
            validated.into_iter().next().unwrap().into();
        assert_eq!(serde_json::to_value(public).unwrap(), fixture);
        for bad in [
            serde_json::json!({"kind":"fine-grained","missingScopes":["repo"]}),
            serde_json::json!({"kind":"classic","missingScopes":["repo","repo"]}),
            serde_json::json!({"kind":"classic","missingScopes":["untrusted"]}),
            serde_json::json!({"kind":"classic","extra":"secret"}),
        ] {
            let mut invalid = fixture.clone();
            invalid["tokenDiagnostics"] = bad;
            assert!(validate_providers(serde_json::json!([invalid])).is_err());
        }
    }
    #[test]
    fn public_dtos_preserve_private_json_fields() {
        let detail: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
        ))
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: std::num::NonZeroU32::new(7712).unwrap(),
        };
        let private = validate_detail(detail.clone(), &request).unwrap();
        let public: goat2_contracts::PullRequestDetail = private.into();
        assert_eq!(serde_json::to_value(public).unwrap(), detail);
        let provider: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/forge_provider_status/full.json"
        ))
        .unwrap();
        let private: ForgeProviderStatus = serde_json::from_value(provider.clone()).unwrap();
        let public: goat2_contracts::ForgeProviderStatus = private.into();
        assert_eq!(serde_json::to_value(public).unwrap(), provider);
    }
}
