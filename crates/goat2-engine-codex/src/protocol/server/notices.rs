//! Payloads of hook, automatic review and operational notifications.

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookNotification {
    pub thread_id: String,
    #[serde(default)]
    pub turn_id: Option<String>,
    pub run: HookRunSummary,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRunSummary {
    pub id: String,
    #[serde(default)]
    pub event_name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub status_message: Option<String>,
    #[serde(default)]
    pub entries: Vec<HookOutputEntry>,
    #[serde(default)]
    pub source_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookOutputEntry {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookPromptFragment {
    #[serde(default)]
    pub hook_run_id: String,
    #[serde(default)]
    pub text: String,
}

/// `item/autoApprovalReview/started` and `completed` (unstable in Codex: only what GOAT reads is
/// typed).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoReview {
    pub thread_id: String,
    pub turn_id: String,
    pub review_id: String,
    /// The reviewed item. None for a network review.
    #[serde(default)]
    pub target_item_id: Option<String>,
    pub review: AutoReviewResult,
    #[serde(default)]
    pub action: Value,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoReviewResult {
    /// inProgress, approved, denied, timedOut, aborted.
    pub status: String,
    #[serde(default)]
    pub rationale: Option<String>,
    #[serde(default)]
    pub risk_level: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrictReviewRequired {
    pub thread_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardianWarning {
    pub thread_id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRerouted {
    pub thread_id: String,
    pub turn_id: String,
    pub from_model: String,
    pub to_model: String,
    #[serde(default)]
    pub reason: String,
}

/// `model/safetyBuffering/updated`: the provider holds the answer for extra checks.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafetyBuffering {
    pub thread_id: String,
    pub turn_id: String,
    pub model: String,
    #[serde(default)]
    pub show_buffering_ui: bool,
}

/// `mcpServer/startupStatus/updated`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStartupStatus {
    #[serde(default)]
    pub thread_id: Option<String>,
    pub name: String,
    /// starting, ready, failed, cancelled.
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub failure_reason: Option<String>,
}

/// `model/list/changed` notification (`{ modelProvider }`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelListChanged {
    #[serde(default)]
    pub model_provider: Option<String>,
}

/// `account/gatewayOAuth/changed` notification (`GatewayOAuthChangedNotification`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOAuthChanged {
    pub provider_id: String,
    pub status: crate::protocol::client::GatewayOAuthStatus,
    #[serde(default)]
    pub auth_url: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub login_id: Option<String>,
}

/// `modelProvider/authRecoveryStarted` and `modelProvider/authRecoveryCompleted`
/// (`AuthRecoveryNotification`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthRecovery {
    pub thread_id: String,
    pub turn_id: String,
    pub provider: String,
    pub message: String,
}

/// Decode `model/list/changed`, `account/gatewayOAuth/changed`, and `modelProvider/authRecovery*`.
pub(super) fn parse_sync_notification(
    method: &str,
    params: Value,
) -> Option<Result<super::Notification, String>> {
    use super::Notification;
    use crate::protocol::methods;
    match method {
        methods::MODEL_LIST_CHANGED => Some(
            serde_json::from_value(params)
                .map(Notification::ModelListChanged)
                .map_err(|e| e.to_string()),
        ),
        methods::ACCOUNT_GATEWAY_OAUTH_CHANGED => Some(
            serde_json::from_value(params)
                .map(Notification::GatewayOAuthChanged)
                .map_err(|e| e.to_string()),
        ),
        methods::MODEL_PROVIDER_AUTH_RECOVERY_STARTED => Some(
            serde_json::from_value(params)
                .map(Notification::AuthRecoveryStarted)
                .map_err(|e| e.to_string()),
        ),
        methods::MODEL_PROVIDER_AUTH_RECOVERY_COMPLETED => Some(
            serde_json::from_value(params)
                .map(Notification::AuthRecoveryCompleted)
                .map_err(|e| e.to_string()),
        ),
        _ => None,
    }
}
