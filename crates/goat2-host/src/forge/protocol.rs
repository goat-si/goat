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
    pub summary: PullRequestSummary,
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

pub(super) fn validate_detail(
    value: Value,
    request: &PullRequestRef,
) -> Result<PullRequestDetail, ForgeError> {
    if !object(
        &value,
        &[
            "summary",
            "body",
            "headSha",
            "reviewers",
            "checks",
            "mergeCapabilities",
        ],
    ) || !optional(&value, "body", Value::is_string)
        || !optional(&value, "headSha", trimmed)
        || !optional(&value, "reviewers", |v| array(v, actor))
        || !optional(&value, "checks", |v| array(v, check))
        || !optional(&value, "mergeCapabilities", merge)
    {
        return Err(ForgeError::Transport);
    }
    validate_summary(
        value.get("summary").cloned().ok_or(ForgeError::Transport)?,
        request,
    )?;
    serde_json::from_value(value).map_err(|_| ForgeError::Transport)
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
        ],
    ) && kind.is_some_and(|s| {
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
