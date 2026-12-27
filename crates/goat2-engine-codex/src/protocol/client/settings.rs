//! Settings changes of a running turn and of the thread.

use serde::Serialize;
use serde_json::Value;

/// `turn/settings/update` params. An omitted member keeps the turn's setting, a null service tier
/// clears it, and nothing clears an effort.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSettingsUpdateParams {
    pub thread_id: String,
    pub turn_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<Option<String>>,
    pub approvals_reviewer: String,
}

/// `thread/settings/update` params, for the turns that start later.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSettingsUpdateParams {
    pub thread_id: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub service_tier: Option<String>,
    pub approval_policy: Value,
    pub approvals_reviewer: String,
    pub sandbox_policy: Value,
}
