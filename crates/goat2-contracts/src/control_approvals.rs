//! What Settings > Agent approvals shows of control.run: the task leases in force and what recent runs did
//! (`GET /api/control/approvals`). Every text is written by the host. A setting's value that only the person may see is
//! left out.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::human_approval::{ApprovalDisplayField, ApprovalRiskClass};
use crate::{RequestId, ThreadId};

/// Ids of the cards that ask a person about a control plan. The first part is a grant request's prefix: the end of the
/// run closes them.
pub const CONTROL_APPROVAL_PREFIX: &str = "grant_control_";

/// Whether this request asks a person about a control plan. The click itself is the person's approval, so only the
/// machine's own app and a phone its owner trusts may answer it. Typed words, a messenger's buttons and other machines
/// may not.
pub fn is_control_approval(id: &RequestId) -> bool {
    id.as_str().starts_with(CONTROL_APPROVAL_PREFIX)
}

/// A task lease that is still in force.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlLeaseView {
    pub lease_id: String,
    pub plan_hash: String,
    pub thread_id: ThreadId,
    /// The names of the machines it covers.
    pub target_nodes: Vec<String>,
    pub risk_class: ApprovalRiskClass,
    /// Unix milliseconds on the host's clock.
    pub expires_at_ms: i64,
    pub signed_display_fields: Vec<ApprovalDisplayField>,
}

/// How a control run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlReceiptStatus {
    /// Every step is in effect.
    Accepted,
    /// Some steps are in effect and some are not.
    Partial,
    /// Nothing changed.
    Rejected,
    /// A step was sent and no answer says whether it landed.
    UnknownOutcome,
}

/// Whether the person can take a run back from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlUndoState {
    Available,
    Undone,
}

/// One control run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlReceiptView {
    pub receipt_id: String,
    pub thread_id: ThreadId,
    pub target_nodes: Vec<String>,
    /// Unix milliseconds on the host's clock.
    pub decided_at_ms: i64,
    pub status: ControlReceiptStatus,
    pub signed_display_fields: Vec<ApprovalDisplayField>,
    /// Absent when no step can be taken back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub undo: Option<ControlUndoState>,
}

/// The answer of `GET /api/control/approvals`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ControlApprovalsSnapshot {
    /// The host's clock now, so a client can move the times to its own.
    pub server_now_ms: i64,
    pub leases: Vec<ControlLeaseView>,
    /// Latest first.
    pub receipts: Vec<ControlReceiptView>,
}

/// The body of `POST /api/control/approvals/revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlLeaseRevokeRequest {
    pub lease_id: String,
}

/// The body of `POST /api/control/approvals/undo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlUndoRequest {
    pub receipt_id: String,
}
