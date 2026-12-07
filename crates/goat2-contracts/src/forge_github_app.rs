//! GitHub App device sign-in status for Settings (forge lane L2, docs/design/forge-github-app.md).
//!
//! Shape adapted from T3 Code (github.com/pingdotgg/t3code @ 1516df5c74d, MIT)
//! packages/source-control-github/src/server/GitHubAppSignIn.ts:92-110 (enabled flag, sign-in prompt,
//! failure reasons). No token, device code or refresh token is ever part of these types.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// What a `forge_github_app` frame asks the host to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ForgeGithubAppAction {
    Status,
    Start,
    Cancel,
    SignOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ForgeGithubAppState {
    SignedOut,
    Pending,
    SignedIn,
}

/// How the last sign-in attempt or session on a host ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ForgeGithubAppOutcome {
    SignedIn,
    SignedOut,
    Expired,
    Denied,
    Cancelled,
    Replaced,
    Failed,
}

/// The code the user enters on GitHub. `verificationUri` is always https on the host's own origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForgeGithubAppPrompt {
    pub user_code: String,
    pub verification_uri: String,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForgeGithubAppResult {
    pub outcome: ForgeGithubAppOutcome,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForgeGithubAppHostStatus {
    pub host: String,
    pub state: ForgeGithubAppState,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub account: Option<String>,
    /// Unix milliseconds; absent for a token that does not expire.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "i64")]
    #[ts(type = "number")]
    pub access_expires_at: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ForgeGithubAppPrompt")]
    pub prompt: Option<ForgeGithubAppPrompt>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ForgeGithubAppResult")]
    pub last_result: Option<ForgeGithubAppResult>,
}

/// Answer to every `forge_github_app` action: the sign-in state of every allowed host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForgeGithubAppStatus {
    /// False when no GitHub App is configured on this host; the Settings card then shows only
    /// `unavailableReason`.
    pub configured: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub unavailable_reason: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub app_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub install_url: Option<String>,
    pub hosts: Vec<ForgeGithubAppHostStatus>,
}
