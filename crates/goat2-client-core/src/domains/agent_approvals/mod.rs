//! Pure projection and sanitization logic for Settings -> Agent approvals
//! and `human_approval/1` signed display cards across native mobile clients.
//!
//! Zero I/O, zero clocks, zero localization strings: returns typed codes,
//! sanitized host facts, and isolated unverified agent text.

mod human_approval;
mod project;
mod types;

#[cfg(test)]
mod tests;

pub use human_approval::{
    extract_safe_origin, format_lease_ttl, project_human_approval_card, sanitize_display_value,
    sanitize_unverified_reason,
};
pub use project::{compact_time_left, project_agent_approvals};
pub use types::{
    AGENT_APPROVALS_SCHEMA_VERSION, AgentApprovalsError, AgentApprovalsInput,
    AgentApprovalsProjection, ApprovalReceiptStatus, ApprovalReceiptUndoState, ApprovalReceiptView,
    ApprovalRiskClass, BotNameEntry, BotReadOnlyAllowTarget, HumanApprovalCardProjection,
    ProjectedLease, ProjectedReceipt, ScopedTaskLeaseView, SignedDisplayField,
    StandingPermissionView, StandingRevokeKind,
};
