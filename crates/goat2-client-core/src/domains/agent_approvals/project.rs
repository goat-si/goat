//! Deterministic projection for Settings -> Agent approvals.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::human_approval::{sanitize_display_fields, sanitize_unverified_reason};
use super::types::{
    AgentApprovalsError, AgentApprovalsInput, AgentApprovalsProjection, ApprovalReceiptStatus,
    ApprovalReceiptUndoState, BotReadOnlyAllowTarget, DEFAULT_RECEIPTS_SHOWN, ProjectedLease,
    ProjectedReceipt, StandingPermissionView, StandingRevokeKind,
};

/// Formats remaining lease time identically to `compactTimeLeft` in `AgentApprovalsSection.tsx`.
pub fn compact_time_left(remaining_ms: i64) -> String {
    let seconds = if remaining_ms <= 0 {
        0
    } else {
        remaining_ms.saturating_add(999) / 1000
    };
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        let rem = seconds % 60;
        format!("{minutes}m {rem}s")
    } else {
        format!("{seconds}s")
    }
}

/// Projects Settings -> Agent approvals state from connectors snapshot, leases, receipts, and inbox count.
pub fn project_agent_approvals(
    input_json: &str,
) -> Result<AgentApprovalsProjection, AgentApprovalsError> {
    let input: AgentApprovalsInput = serde_json::from_str(input_json)
        .map_err(|err| AgentApprovalsError::InvalidJson(err.to_string()))?;

    let is_remote = input
        .remote_machine_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty());

    // Match AgentApprovalsMain: inbox waiting count is for this device/host, not another machine.
    let waiting_count = if is_remote {
        0
    } else {
        input.waiting_count.max(0)
    };

    let active_leases: Vec<ProjectedLease> = input
        .active_leases
        .into_iter()
        .filter(|lease| lease.expires_at_ms > input.now_ms)
        .map(|lease| {
            let remaining_ms = lease.expires_at_ms.saturating_sub(input.now_ms);
            ProjectedLease {
                lease_id: lease.lease_id,
                plan_hash: lease.plan_hash,
                target_nodes: lease.target_nodes,
                risk_class: lease.risk_class,
                risk_tone: lease.risk_class.tone().to_owned(),
                expires_at_ms: lease.expires_at_ms,
                remaining_ms,
                compact_time_left: compact_time_left(remaining_ms),
                signed_display_fields: sanitize_display_fields(&lease.signed_display_fields),
                unverified_agent_reason: lease
                    .unverified_agent_reason
                    .as_deref()
                    .and_then(sanitize_unverified_reason),
                can_revoke: !is_remote && input.supports_lease_revoke,
            }
        })
        .collect();

    let standing = project_standing_permissions(
        input.connectors_snapshot.as_ref(),
        &input.bots,
        !is_remote,
    );

    let mut receipts: Vec<ProjectedReceipt> = input
        .receipts
        .into_iter()
        .map(|receipt| {
            let can_undo = !is_remote
                && input.supports_receipt_undo
                && receipt.status == ApprovalReceiptStatus::Accepted
                && receipt.undo == Some(ApprovalReceiptUndoState::Available);
            ProjectedReceipt {
                receipt_id: receipt.receipt_id,
                target_node: receipt.target_node,
                decided_at_ms: receipt.decided_at_ms,
                status: receipt.status,
                status_tone: receipt.status.tone().to_owned(),
                signed_display_fields: sanitize_display_fields(&receipt.signed_display_fields),
                unverified_agent_reason: receipt
                    .unverified_agent_reason
                    .as_deref()
                    .and_then(sanitize_unverified_reason),
                undo: receipt.undo,
                can_undo,
            }
        })
        .collect();

    receipts.sort_by(|a, b| {
        b.decided_at_ms
            .cmp(&a.decided_at_ms)
            .then_with(|| a.receipt_id.cmp(&b.receipt_id))
    });

    let is_empty_active = active_leases.is_empty() && standing.is_empty();

    Ok(AgentApprovalsProjection {
        waiting_count,
        active_leases,
        standing,
        receipts,
        default_receipts_shown: DEFAULT_RECEIPTS_SHOWN,
        is_empty_active,
        is_remote_read_only: is_remote,
    })
}

fn project_standing_permissions(
    snapshot: Option<&Value>,
    bots: &[super::types::BotNameEntry],
    can_revoke: bool,
) -> Vec<StandingPermissionView> {
    let Some(root) = snapshot.and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut app_names: HashMap<&str, &str> = HashMap::new();
    if let Some(connectors) = root.get("connectors").and_then(Value::as_array) {
        for item in connectors {
            if let (Some(id), Some(name)) = (
                non_empty_str(item.get("id")),
                non_empty_str(item.get("displayName")),
            ) {
                app_names.insert(id, name);
            }
        }
    }

    let mut bot_names: HashMap<&str, &str> = HashMap::new();
    for entry in bots {
        let id = entry.id.trim();
        let name = entry.name.trim();
        if !id.is_empty() && !name.is_empty() {
            bot_names.insert(id, name);
        }
    }

    let mut rows = Vec::new();

    if let Some(grants) = root.get("standingGrants").and_then(Value::as_array) {
        for grant in grants {
            let Some(grant_id) = non_empty_str(grant.get("grantId")) else {
                continue;
            };
            let connector_id = non_empty_str(grant.get("connectorId")).unwrap_or_default();
            let account = non_empty_str(grant.get("accountId")).unwrap_or_default();
            let action = non_empty_str(grant.get("action")).unwrap_or_default();
            let target = non_empty_str(grant.get("recipientOrTarget")).map(str::to_owned);
            let created_at_ms = grant.get("createdAtMs").and_then(Value::as_i64);
            let app = app_names
                .get(connector_id)
                .copied()
                .unwrap_or(connector_id)
                .to_owned();

            rows.push(StandingPermissionView {
                grant_id: grant_id.to_owned(),
                app,
                account: account.to_owned(),
                action: action.to_owned(),
                target,
                bot: None,
                created_at_ms,
                revoke_kind: StandingRevokeKind::StandingGrant,
                revoke_bot_allow: None,
                can_revoke,
            });
        }
    }

    if let Some(allows) = root.get("botReadOnlyAllows").and_then(Value::as_array) {
        for allow in allows {
            let (Some(bot_id), Some(connector_id), Some(account_id), Some(tool_name)) = (
                non_empty_str(allow.get("botId")),
                non_empty_str(allow.get("connectorId")),
                non_empty_str(allow.get("accountId")),
                non_empty_str(allow.get("toolName")),
            ) else {
                continue;
            };
            let app = app_names
                .get(connector_id)
                .copied()
                .unwrap_or(connector_id)
                .to_owned();
            let bot = bot_names.get(bot_id).copied().unwrap_or(bot_id).to_owned();
            let grant_id = json!(["bot", bot_id, connector_id, account_id, tool_name]).to_string();

            rows.push(StandingPermissionView {
                grant_id,
                app,
                account: account_id.to_owned(),
                action: tool_name.to_owned(),
                target: None,
                bot: Some(bot),
                created_at_ms: None,
                revoke_kind: StandingRevokeKind::BotReadOnlyAllow,
                revoke_bot_allow: Some(BotReadOnlyAllowTarget {
                    bot_id: bot_id.to_owned(),
                    connector_id: connector_id.to_owned(),
                    account_id: account_id.to_owned(),
                    tool_name: tool_name.to_owned(),
                }),
                can_revoke,
            });
        }
    }

    rows
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
