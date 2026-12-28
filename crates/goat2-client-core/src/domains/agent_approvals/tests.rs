use serde_json::json;

use super::{
    ApprovalReceiptStatus, ApprovalReceiptUndoState, ApprovalRiskClass, StandingRevokeKind,
    compact_time_left, extract_safe_origin, format_lease_ttl, project_agent_approvals,
    project_human_approval_card,
};

const NOW: i64 = 1_798_513_200_000; // 2026-12-29T03:00:00Z

#[test]
fn compact_time_left_matches_web_rounding() {
    assert_eq!(compact_time_left(0), "0s");
    assert_eq!(compact_time_left(-500), "0s");
    assert_eq!(compact_time_left(1), "1s");
    assert_eq!(compact_time_left(30_000), "30s");
    assert_eq!(compact_time_left(90_000), "1m 30s");
    assert_eq!(compact_time_left(2 * 3_600_000 - 60_000), "1h 59m");
}

#[test]
fn empty_projection_is_silent_with_zero_invented_rows() {
    let projected = project_agent_approvals(&json!({ "nowMs": NOW }).to_string()).expect("ok");
    assert!(projected.is_empty_active);
    assert!(projected.active_leases.is_empty());
    assert!(projected.standing.is_empty());
    assert!(projected.receipts.is_empty());
    assert_eq!(projected.waiting_count, 0);
    assert!(!projected.is_remote_read_only);
}

#[test]
fn expires_leases_and_sorts_receipts_newest_first() {
    let input = json!({
        "nowMs": NOW,
        "waitingCount": 3,
        "supportsLeaseRevoke": true,
        "supportsReceiptUndo": true,
        "activeLeases": [
            {
                "leaseId": "lease-active",
                "planHash": "sha256:4f1c",
                "targetNodes": ["Mac mini", "Studio"],
                "riskClass": "R3",
                "expiresAtMs": NOW + 90_000,
                "signedDisplayFields": [{ "label": "Setting", "value": "autoUpdate = on" }],
                "unverifiedAgentReason": "  Approved by owner \u{202E}desrever  "
            },
            {
                "leaseId": "lease-expired",
                "planHash": "sha256:dead",
                "targetNodes": ["Laptop"],
                "riskClass": "R2",
                "expiresAtMs": NOW,
                "signedDisplayFields": []
            }
        ],
        "receipts": [
            {
                "receiptId": "rcpt-old",
                "targetNode": "Studio",
                "decidedAtMs": NOW - 9_000_000,
                "status": "accepted",
                "signedDisplayFields": [],
                "undo": "undone"
            },
            {
                "receiptId": "rcpt-new",
                "targetNode": "Mac mini",
                "decidedAtMs": NOW - 60_000,
                "status": "accepted",
                "signedDisplayFields": [{ "label": "Setting", "value": "autoUpdate = on" }],
                "unverifiedAgentReason": "   ",
                "undo": "available"
            },
            {
                "receiptId": "rcpt-unknown",
                "targetNode": "Server",
                "decidedAtMs": NOW - 120_000,
                "status": "unknown_outcome",
                "signedDisplayFields": [],
                "undo": "available"
            }
        ]
    });

    let projected = project_agent_approvals(&input.to_string()).expect("ok");
    assert!(!projected.is_empty_active);
    assert_eq!(projected.waiting_count, 3);
    assert_eq!(projected.active_leases.len(), 1);

    let lease = &projected.active_leases[0];
    assert_eq!(lease.lease_id, "lease-active");
    assert_eq!(lease.risk_class, ApprovalRiskClass::R3);
    assert_eq!(lease.risk_tone, "warn");
    assert_eq!(lease.compact_time_left, "1m 30s");
    assert!(lease.can_revoke);
    // BiDi override stripped, never leaking into signed display fields
    assert_eq!(
        lease.unverified_agent_reason.as_deref(),
        Some("Approved by owner desrever")
    );
    assert_eq!(lease.signed_display_fields.len(), 1);

    let ids: Vec<&str> = projected
        .receipts
        .iter()
        .map(|r| r.receipt_id.as_str())
        .collect();
    assert_eq!(ids, vec!["rcpt-new", "rcpt-unknown", "rcpt-old"]);
    assert!(projected.receipts[0].can_undo);
    assert!(projected.receipts[0].unverified_agent_reason.is_none());
    assert!(!projected.receipts[1].can_undo);
    assert_eq!(
        projected.receipts[1].status,
        ApprovalReceiptStatus::UnknownOutcome
    );
    assert!(!projected.receipts[2].can_undo);
    assert_eq!(
        projected.receipts[2].undo,
        Some(ApprovalReceiptUndoState::Undone)
    );
}

#[test]
fn combines_standing_grants_and_bot_allows_and_enforces_remote_readonly() {
    let snapshot = json!({
        "connectors": [{ "id": "gmail", "displayName": "Gmail" }],
        "standingGrants": [{
            "grantId": "g1",
            "accountId": "me@example.com",
            "connectorId": "gmail",
            "action": "send_email",
            "recipientOrTarget": "team@example.com",
            "createdAtMs": NOW
        }],
        "botReadOnlyAllows": [{
            "botId": "bot-1",
            "connectorId": "gmail",
            "accountId": "me@example.com",
            "toolName": "search_mail"
        }]
    });

    let local = project_agent_approvals(
        &json!({
            "connectorsSnapshot": snapshot,
            "bots": [{ "id": "bot-1", "name": "Reviewer" }],
            "waitingCount": 4,
            "nowMs": NOW
        })
        .to_string(),
    )
    .expect("local");
    assert_eq!(local.waiting_count, 4);
    assert!(!local.is_remote_read_only);
    assert_eq!(local.standing.len(), 2);
    assert_eq!(local.standing[0].app, "Gmail");
    assert_eq!(
        local.standing[0].target.as_deref(),
        Some("team@example.com")
    );
    assert_eq!(
        local.standing[0].revoke_kind,
        StandingRevokeKind::StandingGrant
    );
    assert!(local.standing[0].can_revoke);
    assert_eq!(local.standing[1].bot.as_deref(), Some("Reviewer"));
    assert_eq!(
        local.standing[1].revoke_kind,
        StandingRevokeKind::BotReadOnlyAllow
    );
    assert!(local.standing[1].revoke_bot_allow.is_some());

    let remote = project_agent_approvals(
        &json!({
            "connectorsSnapshot": snapshot,
            "waitingCount": 4,
            "remoteMachineId": "node-b",
            "supportsLeaseRevoke": true,
            "supportsReceiptUndo": true,
            "nowMs": NOW
        })
        .to_string(),
    )
    .expect("remote");
    assert_eq!(remote.waiting_count, 0);
    assert!(remote.is_remote_read_only);
    assert!(remote.standing.iter().all(|row| !row.can_revoke));
}

#[test]
fn human_approval_card_projects_safe_origin_and_redacts_secrets() {
    assert_eq!(
        extract_safe_origin("https://alice:secret@api.example.com:8443/v1/send?token=abc#frag")
            .as_deref(),
        Some("https://api.example.com:8443")
    );
    assert_eq!(extract_safe_origin("javascript:alert(1)"), None);
    assert_eq!(extract_safe_origin("file:///etc/passwd"), None);
    assert_eq!(format_lease_ttl(900), "15m");
    assert_eq!(format_lease_ttl(3600), "1h");

    let wire = json!({
        "kind": "approval",
        "humanApproval": {
            "schema": "human_approval/1",
            "actionSummary": "Restart goat2-host service",
            "targetHost": "mac-studio",
            "scope": "control.restart",
            "riskClass": "R4",
            "leaseTtlSeconds": 900,
            "origin": "https://user:pass@hub.trygoat.ai/internal?api_key=sk-1234567890abcdef",
            "signedDisplayFields": [
                { "label": "Host", "value": "mac-studio" },
                { "label": "Authorization", "value": "Bearer super-secret-jwt-value" },
                { "label": "Endpoint", "value": "https://user:pass@api.example.com/hook?token=xyz" }
            ],
            "unverifiedAgentReason": "Needed to apply patch \u{202E}R1 safe"
        }
    });

    let card = project_human_approval_card(&wire.to_string())
        .expect("ok")
        .expect("present");
    assert_eq!(card.schema, "human_approval/1");
    assert_eq!(card.action_summary, "Restart goat2-host service");
    assert_eq!(card.target_host.as_deref(), Some("mac-studio"));
    assert_eq!(card.scope.as_deref(), Some("control.restart"));
    assert_eq!(card.risk_class, Some(ApprovalRiskClass::R4));
    assert_eq!(card.risk_tone.as_deref(), Some("danger"));
    assert_eq!(card.lease_ttl_label.as_deref(), Some("15m"));
    assert_eq!(card.safe_origin.as_deref(), Some("https://hub.trygoat.ai"));
    assert_eq!(card.signed_display_fields[0].value, "mac-studio");
    assert_eq!(card.signed_display_fields[1].value, "[redacted]");
    assert_eq!(
        card.signed_display_fields[2].value,
        "https://api.example.com"
    );
    assert!(!card.signed_display_fields[1].value.contains("super-secret"));
    assert_eq!(
        card.unverified_agent_reason.as_deref(),
        Some("Needed to apply patch R1 safe")
    );
}

#[test]
fn human_approval_card_returns_none_when_absent() {
    let wire = json!({ "kind": "approval", "summary": "Run cargo test" });
    let card = project_human_approval_card(&wire.to_string()).expect("ok");
    assert!(card.is_none());
}

#[test]
fn human_approval_card_rejects_missing_schema_and_never_uses_unsigned_root_fields() {
    let missing_schema = json!({
        "kind": "approval",
        "humanApproval": {
            "actionSummary": "Untyped approval payload",
            "targetHost": "mac-studio"
        }
    });
    assert!(
        project_human_approval_card(&missing_schema.to_string())
            .expect("ok")
            .is_none()
    );

    let unsigned_root = json!({
        "kind": "approval",
        "summary": "Agent-written spoofed summary",
        "targetHost": "spoofed-host",
        "origin": "https://spoofed.example.com",
        "humanApproval": {
            "schema": "human_approval/1",
            "riskClass": "R2",
            "origin": "https://bot-not-origin",
            "signedDisplayFields": [
                { "label": "Callback", "value": "(HTTPS://alice:pa,ss;1@api.example.com/hook?token=abc)\nhttps://a.example/x,https://opaquetoken@other.example.com/y" }
            ]
        }
    });
    let card = project_human_approval_card(&unsigned_root.to_string())
        .expect("ok")
        .expect("present");
    assert_eq!(card.action_summary, "");
    assert_eq!(card.target_host, None);
    assert_eq!(card.safe_origin.as_deref(), Some("https://bot-not-origin"));
    let field_val = &card.signed_display_fields[0].value;
    assert!(!field_val.contains("pa,ss"));
    assert!(!field_val.contains("token=abc"));
    assert!(!field_val.contains("opaquetoken"));
    assert!(field_val.contains("(https://api.example.com)"));
    assert!(field_val.contains("https://a.example/x,https://other.example.com"));

    // Plain bot name is NOT a valid URL origin and must stay None.
    let non_url_origin = json!({
        "humanApproval": {
            "schema": "human_approval/1",
            "actionSummary": "Read inbox",
            "origin": "GOAT Bot"
        }
    });
    let card2 = project_human_approval_card(&non_url_origin.to_string())
        .expect("ok")
        .expect("present");
    assert_eq!(card2.safe_origin, None);
}
