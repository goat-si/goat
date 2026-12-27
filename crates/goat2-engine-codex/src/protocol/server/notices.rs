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
