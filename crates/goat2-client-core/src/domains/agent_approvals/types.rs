//! Typed contracts for Agent approvals projection and `human_approval/1` cards.
//! Field names mirror `apps/web/src/providers/AgentApprovalsSection.tsx` 1:1.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Version of the Agent approvals FFI JSON envelope.
pub const AGENT_APPROVALS_SCHEMA_VERSION: i32 = 1;

/// Default number of recent receipts shown before "Show all N".
pub const DEFAULT_RECEIPTS_SHOWN: i32 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AgentApprovalsError {
    #[error("invalid json input: {0}")]
    InvalidJson(String),
}

impl AgentApprovalsError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidJson(_) => "invalid_json",
        }
    }
}

/// Risk class assigned by the control plane (`R1`..`R4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ApprovalRiskClass {
    R1,
    R2,
    R3,
    R4,
}

impl ApprovalRiskClass {
    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "R1" => Some(Self::R1),
            "R2" => Some(Self::R2),
            "R3" => Some(Self::R3),
            "R4" => Some(Self::R4),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::R1 => "R1",
            Self::R2 => "R2",
            Self::R3 => "R3",
            Self::R4 => "R4",
        }
    }

    /// Semantic pill tone matching `AgentApprovalsSection.tsx`.
    pub fn tone(self) -> &'static str {
        match self {
            Self::R1 | Self::R2 => "muted",
            Self::R3 => "warn",
            Self::R4 => "danger",
        }
    }
}

/// One line of signed facts written by the host that holds the target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedDisplayField {
    pub label: String,
    pub value: String,
}

/// Raw task lease input matching `ScopedTaskLeaseView` in `AgentApprovalsSection.tsx`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedTaskLeaseView {
    pub lease_id: String,
    pub plan_hash: String,
    #[serde(default)]
    pub target_nodes: Vec<String>,
    pub risk_class: ApprovalRiskClass,
    pub expires_at_ms: i64,
    #[serde(default)]
    pub signed_display_fields: Vec<SignedDisplayField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified_agent_reason: Option<String>,
}

/// Projected active lease with deterministic countdown and sanitized fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedLease {
    pub lease_id: String,
    pub plan_hash: String,
    pub target_nodes: Vec<String>,
    pub risk_class: ApprovalRiskClass,
    pub risk_tone: String,
    pub expires_at_ms: i64,
    pub remaining_ms: i64,
    pub compact_time_left: String,
    pub signed_display_fields: Vec<SignedDisplayField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified_agent_reason: Option<String>,
    pub can_revoke: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalReceiptStatus {
    Accepted,
    Rejected,
    UnknownOutcome,
}

impl ApprovalReceiptStatus {
    pub fn tone(self) -> &'static str {
        match self {
            Self::Accepted => "muted",
            Self::Rejected => "danger",
            Self::UnknownOutcome => "warn",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalReceiptUndoState {
    Available,
    Undone,
}

/// Raw approval receipt input matching `ApprovalReceiptView` in `AgentApprovalsSection.tsx`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalReceiptView {
    pub receipt_id: String,
    pub target_node: String,
    pub decided_at_ms: i64,
    pub status: ApprovalReceiptStatus,
    #[serde(default)]
    pub signed_display_fields: Vec<SignedDisplayField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified_agent_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<ApprovalReceiptUndoState>,
}

/// Projected approval receipt sorted newest-first with undo eligibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedReceipt {
    pub receipt_id: String,
    pub target_node: String,
    pub decided_at_ms: i64,
    pub status: ApprovalReceiptStatus,
    pub status_tone: String,
    pub signed_display_fields: Vec<SignedDisplayField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified_agent_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<ApprovalReceiptUndoState>,
    pub can_undo: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandingRevokeKind {
    StandingGrant,
    #[serde(rename = "bot_readonly_allow")]
    BotReadOnlyAllow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotReadOnlyAllowTarget {
    pub bot_id: String,
    pub connector_id: String,
    pub account_id: String,
    pub tool_name: String,
}

/// Standing permission row matching `StandingPermissionView` in `AgentApprovalsSection.tsx`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StandingPermissionView {
    pub grant_id: String,
    pub app: String,
    pub account: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    pub revoke_kind: StandingRevokeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoke_bot_allow: Option<BotReadOnlyAllowTarget>,
    pub can_revoke: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotNameEntry {
    pub id: String,
    pub name: String,
}

/// Input bundle passed to `project_agent_approvals`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentApprovalsInput {
    #[serde(default)]
    pub connectors_snapshot: Option<Value>,
    #[serde(default)]
    pub bots: Vec<BotNameEntry>,
    #[serde(default)]
    pub active_leases: Vec<ScopedTaskLeaseView>,
    #[serde(default)]
    pub receipts: Vec<ApprovalReceiptView>,
    #[serde(default)]
    pub now_ms: i64,
    #[serde(default)]
    pub waiting_count: i32,
    #[serde(default)]
    pub remote_machine_id: Option<String>,
    #[serde(default)]
    pub supports_lease_revoke: bool,
    #[serde(default)]
    pub supports_receipt_undo: bool,
}

/// Complete deterministic projection for Settings -> Agent approvals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentApprovalsProjection {
    pub waiting_count: i32,
    pub active_leases: Vec<ProjectedLease>,
    pub standing: Vec<StandingPermissionView>,
    pub receipts: Vec<ProjectedReceipt>,
    pub default_receipts_shown: i32,
    pub is_empty_active: bool,
    pub is_remote_read_only: bool,
}

/// Projected `human_approval/1` signed display card fields for native approval cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HumanApprovalCardProjection {
    pub schema: String,
    pub action_summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_class: Option<ApprovalRiskClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_ttl_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_ttl_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_origin: Option<String>,
    pub signed_display_fields: Vec<SignedDisplayField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified_agent_reason: Option<String>,
}
