//! Wire contracts for inspecting and cancelling durable `bot.wait_until` watches over WebSocket.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{BotId, ThreadId};

/// One active `bot.wait_until` watch stored by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotWaitItem {
    pub wait_id: String,
    pub bot_id: BotId,
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worker_thread_id: Option<ThreadId>,
    pub kind: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    pub state: String,
    pub created_at: String,
    pub expires_at: String,
    pub next_poll_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub saw_text: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fired_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fired_at: Option<String>,
}

/// One triggered wait wake awaiting delivery to its bot or worker thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotPendingWakeItem {
    pub wait_id: String,
    pub bot_id: BotId,
    pub thread_id: ThreadId,
    pub kind: String,
    pub reason: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fired_at: Option<String>,
    pub attempts: u32,
}

/// Result of `list_bot_waits`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotWaitsSnapshot {
    pub waits: Vec<BotWaitItem>,
    pub pending_wakes: Vec<BotPendingWakeItem>,
}

/// Result of `cancel_bot_wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotWaitCancelResult {
    pub wait_id: String,
    pub cancelled: bool,
}
