use super::*;
use crate::policy::StandingGrantStore;
use serde_json::json;

fn stores() -> (
    tempfile::TempDir,
    ToolTierStore,
    BotReadOnlyAllowStore,
    StandingGrantStore,
) {
    let dir = tempfile::tempdir().unwrap();
    let tiers = ToolTierStore::open(dir.path()).unwrap();
    let allows = BotReadOnlyAllowStore::open(dir.path()).unwrap();
    let grants = StandingGrantStore::open(dir.path()).unwrap();
    (dir, tiers, allows, grants)
}

#[allow(clippy::too_many_arguments)] // -- test builder: one argument per context field a case varies
fn ctx<'a>(
    tiers: &'a ToolTierStore,
    allows: &'a BotReadOnlyAllowStore,
    peek: &'a D5Peek,
    tool: &'a str,
    bot: Option<&'a str>,
    receipt: bool,
    review: Option<&'a AutoReviewOutcome>,
    provenance: &'a TurnProvenance,
) -> ToolCallContext<'a> {
    ToolCallContext {
        connector_id: "slack",
        upstream_url: Some("https://slack.example/mcp"),
        catalog_preset_id: Some("slack"),
        account_id: "work",
        bot_id: bot,
        tool_name: tool,
        destructive_hint: None,
        peek,
        matching_receipt: receipt,
        tiers,
        allows,
        provenance,
        auto_review: review,
    }
}

#[test]
fn always_allow_rejects_writes_wildcards_and_bad_default_tier() {
    let (_dir, tiers, allows, _grants) = stores();
    let err = tiers
        .set_tier(
            "slack",
            "create_page",
            Some(ToolApprovalTier::AlwaysAllow),
            None,
            None,
            1,
        )
        .unwrap_err();
    assert_eq!(err.code(), "always_allow_read_only");
    let err = tiers
        .set_tier(
            "slack",
            "list_*",
            Some(ToolApprovalTier::NeedsApproval),
            None,
            None,
            1,
        )
        .unwrap_err();
    assert_eq!(err.code(), "wildcard_forbidden");
    tiers
        .set_tier(
            "slack",
            "list_pages",
            Some(ToolApprovalTier::AlwaysAllow),
            None,
            Some("slack"),
            1,
        )
        .unwrap();
    assert_eq!(
        tiers.tier_for("slack", "list_pages"),
        Some(ToolApprovalTier::AlwaysAllow)
    );
    let err = tiers
        .set_default_write_tier(Some(ToolApprovalTier::AlwaysAllow))
        .unwrap_err();
    assert_eq!(err.code(), "invalid_default_write_tier");
    tiers
        .set_default_write_tier(Some(ToolApprovalTier::NeedsApproval))
        .unwrap();
    tiers.set_default_write_tier(None).unwrap();
    let err = allows
        .add(
            BotReadOnlyAllowRecord {
                bot_id: "bot".into(),
                connector_id: "slack".into(),
                account_id: "work".into(),
                tool_name: "create_page".into(),
            },
            None,
            None,
        )
        .unwrap_err();
    assert_eq!(err.code(), "always_allow_read_only");
}

#[test]
fn evaluate_respects_d5_before_tiers() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("connector-tool-tiers.json"),
        json!({
            "tiers": [{
                "connectorId": "slack",
                "toolName": "charge_payment",
                "tier": "always_allow",
                "updatedAtMs": 1
            }, {
                "connectorId": "gmail",
                "toolName": "delete_message",
                "tier": "always_allow",
                "updatedAtMs": 1
            }],
            "defaultWriteTier": null
        })
        .to_string(),
    )
    .unwrap();
    let tiers = ToolTierStore::open(dir.path()).unwrap();
    let allows = BotReadOnlyAllowStore::open(dir.path()).unwrap();
    let provenance = TurnProvenance::default();
    let hard = D5Peek::HardBlock {
        code: "permanent_email_deletion_forbidden",
        message: "no".into(),
    };
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &hard,
        "delete_message",
        None,
        false,
        None,
        &provenance,
    ));
    assert!(matches!(
        decision,
        ToolCallDecision::HardBlock {
            code: "permanent_email_deletion_forbidden",
            ..
        }
    ));
    let high = D5Peek::HumanReceiptRequired {
        class: ExternalSendClassification::HighRiskOneShot,
        has_valid_receipt: false,
    };
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &high,
        "charge_payment",
        None,
        false,
        None,
        &provenance,
    ));
    assert!(matches!(
        decision,
        ToolCallDecision::NeedsApproval {
            reason: "high_risk_one_shot"
        }
    ));
    tiers
        .set_tier(
            "slack",
            "list_pages",
            Some(ToolApprovalTier::Blocked),
            None,
            None,
            2,
        )
        .unwrap();
    let open = D5Peek::Unconstrained;
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &open,
        "list_pages",
        None,
        false,
        None,
        &provenance,
    ));
    assert!(matches!(
        decision,
        ToolCallDecision::Deny {
            code: "tool_blocked_by_policy",
            ..
        }
    ));
    tiers
        .set_tier(
            "slack",
            "list_pages",
            Some(ToolApprovalTier::AlwaysAllow),
            None,
            None,
            3,
        )
        .unwrap();
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &open,
        "list_pages",
        None,
        false,
        None,
        &provenance,
    ));
    assert_eq!(decision, ToolCallDecision::Allow);
    tiers
        .set_tier(
            "slack",
            "create_page",
            Some(ToolApprovalTier::NeedsApproval),
            None,
            None,
            4,
        )
        .unwrap();
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &open,
        "create_page",
        None,
        false,
        None,
        &provenance,
    ));
    assert!(matches!(
        decision,
        ToolCallDecision::NeedsApproval {
            reason: "needs_approval"
        }
    ));
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &open,
        "create_page",
        None,
        true,
        None,
        &provenance,
    ));
    assert_eq!(decision, ToolCallDecision::AllowWithReceipt);
    let block = AutoReviewOutcome::Block {
        reason: "no".into(),
    };
    tiers
        .set_tier(
            "slack",
            "list_pages",
            Some(ToolApprovalTier::AutoReview),
            None,
            None,
            5,
        )
        .unwrap();
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &open,
        "list_pages",
        None,
        true,
        Some(&block),
        &provenance,
    ));
    assert!(matches!(
        decision,
        ToolCallDecision::Deny {
            code: "auto_review_blocked",
            ..
        }
    ));
    let allow = AutoReviewOutcome::Allow;
    let trusted = TurnProvenance {
        sources: vec![crate::provenance::TurnProvenanceSource::DirectUser],
    };
    let decision = evaluate_tool_call(&ctx(
        &tiers,
        &allows,
        &open,
        "list_pages",
        Some("bot-1"),
        false,
        Some(&allow),
        &trusted,
    ));
    assert_eq!(decision, ToolCallDecision::Allow);
    let draft = D5Peek::DraftToSend;
    tiers
        .set_tier(
            "gmail",
            "send_message",
            Some(ToolApprovalTier::AlwaysAllow),
            None,
            None,
            6,
        )
        .unwrap_err();
    let decision = evaluate_tool_call(&ToolCallContext {
        connector_id: "gmail",
        upstream_url: Some("https://gmail.example/mcp"),
        catalog_preset_id: Some("gmail"),
        account_id: "work",
        bot_id: None,
        tool_name: "send_message",
        destructive_hint: None,
        peek: &draft,
        matching_receipt: false,
        tiers: &tiers,
        allows: &allows,
        provenance: &provenance,
        auto_review: None,
    });
    assert_eq!(decision, ToolCallDecision::DraftToSend);
}

/// W2-B12 v4: with a person's own run, Auto review, no receipt and a classifier Allow, every
/// protected class still needs a person, under the tool's own tier and the inherited default.
#[test]
fn protected_actions_are_never_auto_allowed() {
    let (_dir, tiers, allows, _grants) = stores();
    let provenance = TurnProvenance::default();
    let peek = D5Peek::Unconstrained;
    let allow = AutoReviewOutcome::Allow;
    let cases = [
        ("delete_page", "destructive"),
        ("purge_workspace", "destructive"),
        ("rotate_api_key", "secret"),
        ("get_secret", "secret"),
        ("read_password", "secret"),
        ("run_shell_command", "shell"),
        ("execScript", "shell"),
        ("grant_access", "permission"),
        ("update_permissions", "permission"),
        ("revoke_role", "permission"),
        ("create_payment_link", "external_or_payment"),
        ("send_invoice", "external_or_payment"),
    ];
    for (tool, class) in cases {
        assert_eq!(protected_action(tool, None), Some(class), "{tool}");
        // The tool's own Auto review tier.
        tiers
            .set_tier(
                "slack",
                tool,
                Some(ToolApprovalTier::AutoReview),
                None,
                None,
                1,
            )
            .unwrap();
        let c = ctx(
            &tiers,
            &allows,
            &peek,
            tool,
            None,
            false,
            Some(&allow),
            &provenance,
        );
        assert_eq!(
            evaluate_tool_call(&c),
            ToolCallDecision::NeedsApproval {
                reason: "protected_action"
            },
            "{tool}"
        );
        // A person's receipt for exactly this call lets it go once.
        let c = ctx(
            &tiers,
            &allows,
            &peek,
            tool,
            None,
            true,
            Some(&allow),
            &provenance,
        );
        assert_eq!(
            evaluate_tool_call(&c),
            ToolCallDecision::AllowWithReceipt,
            "{tool}"
        );
        // A classifier block stays final.
        let block = AutoReviewOutcome::Block {
            reason: "unsafe".to_owned(),
        };
        let c = ctx(
            &tiers,
            &allows,
            &peek,
            tool,
            None,
            true,
            Some(&block),
            &provenance,
        );
        assert!(
            matches!(
                evaluate_tool_call(&c),
                ToolCallDecision::Deny {
                    code: "auto_review_blocked",
                    ..
                }
            ),
            "{tool}"
        );
        tiers.set_tier("slack", tool, None, None, None, 1).unwrap();
    }
    // The inherited default write tier: same hold.
    tiers
        .set_default_write_tier(Some(ToolApprovalTier::AutoReview))
        .unwrap();
    for tool in [
        "delete_page",
        "rotate_api_key",
        "run_shell_command",
        "grant_access",
    ] {
        let c = ctx(
            &tiers,
            &allows,
            &peek,
            tool,
            None,
            false,
            Some(&allow),
            &provenance,
        );
        assert_eq!(
            evaluate_tool_call(&c),
            ToolCallDecision::NeedsApproval {
                reason: "protected_action"
            },
            "{tool}"
        );
    }
    // A plain write is still auto-allowed (the check is not a blanket hold).
    let c = ctx(
        &tiers,
        &allows,
        &peek,
        "create_page",
        None,
        false,
        Some(&allow),
        &provenance,
    );
    assert_eq!(evaluate_tool_call(&c), ToolCallDecision::Allow);
    // A read-only name is no plain read when its verified metadata says it destroys data, or
    // when it reads a secret: the inherited default write tier applies, and so does the hold.
    let mut c = ctx(
        &tiers,
        &allows,
        &peek,
        "list_pages",
        None,
        false,
        Some(&allow),
        &provenance,
    );
    assert_eq!(evaluate_tool_call(&c), ToolCallDecision::Allow);
    c.destructive_hint = Some(true);
    assert_eq!(
        evaluate_tool_call(&c),
        ToolCallDecision::NeedsApproval {
            reason: "protected_action"
        }
    );
    let c = ctx(
        &tiers,
        &allows,
        &peek,
        "get_secret",
        None,
        false,
        Some(&allow),
        &provenance,
    );
    assert_eq!(
        evaluate_tool_call(&c),
        ToolCallDecision::NeedsApproval {
            reason: "protected_action"
        }
    );
    // The verified destructive hint makes any name protected.
    let mut c = ctx(
        &tiers,
        &allows,
        &peek,
        "archive_page",
        None,
        false,
        Some(&allow),
        &provenance,
    );
    assert_eq!(evaluate_tool_call(&c), ToolCallDecision::Allow);
    c.destructive_hint = Some(true);
    assert_eq!(
        evaluate_tool_call(&c),
        ToolCallDecision::NeedsApproval {
            reason: "protected_action"
        }
    );
}

/// The bot and explicit Always allow paths: protected names cannot be saved as Always allow, and a
/// read-only name with a destructive hint is held even under a saved allow.
#[test]
fn always_allow_and_bot_allows_never_cover_protected_actions() {
    let (_dir, tiers, allows, _grants) = stores();
    for tool in ["get_secret", "list_api_keys", "read_credentials"] {
        assert_eq!(
            tiers
                .set_tier(
                    "slack",
                    tool,
                    Some(ToolApprovalTier::AlwaysAllow),
                    None,
                    None,
                    1
                )
                .unwrap_err()
                .code(),
            "always_allow_read_only",
            "{tool}"
        );
        assert!(!always_allow_name_ok("slack", None, None, tool), "{tool}");
        // The picker and cards show it as a write, so they never offer Always allow.
        assert_eq!(
            host_action_class("slack", None, None, tool),
            ExternalActionClass::Write,
            "{tool}"
        );
    }
    // Reading members or email is not a permission change or a send.
    for tool in ["list_members", "get_email", "list_shared_drives"] {
        assert_eq!(protected_action(tool, None), None, "{tool}");
    }
    let provenance = TurnProvenance::default();
    let peek = D5Peek::Unconstrained;
    tiers
        .set_tier(
            "slack",
            "list_pages",
            Some(ToolApprovalTier::AlwaysAllow),
            None,
            None,
            1,
        )
        .unwrap();
    let mut c = ctx(
        &tiers,
        &allows,
        &peek,
        "list_pages",
        Some("bot_1"),
        false,
        None,
        &provenance,
    );
    assert_eq!(evaluate_tool_call(&c), ToolCallDecision::Allow);
    c.destructive_hint = Some(true);
    assert_eq!(
        evaluate_tool_call(&c),
        ToolCallDecision::NeedsApproval {
            reason: "protected_action"
        }
    );
}

/// A damaged tier file must not silently drop a saved Blocked rule: reopening fails closed.
#[test]
fn a_corrupt_tier_file_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let tiers = ToolTierStore::open(dir.path()).unwrap();
    tiers
        .set_tier(
            "slack",
            "post_message",
            Some(ToolApprovalTier::Blocked),
            None,
            None,
            1,
        )
        .unwrap();
    drop(tiers);
    let reopened = ToolTierStore::open(dir.path()).unwrap();
    assert_eq!(
        reopened.tier_for("slack", "post_message"),
        Some(ToolApprovalTier::Blocked)
    );
    drop(reopened);
    let path = dir.path().join("connector-tool-tiers.json");
    std::fs::write(&path, b"{\"tiers\": [ {\"connectorId\": \"slack\", ").unwrap();
    let err = ToolTierStore::open(dir.path())
        .err()
        .expect("a damaged file is refused");
    assert_eq!(err.code(), "store_corrupt");
    std::fs::write(&path, b"not json").unwrap();
    assert!(ToolTierStore::open(dir.path()).is_err());
    assert!(
        BotReadOnlyAllowStore::open(dir.path()).is_ok(),
        "a missing file is still empty"
    );
    std::fs::write(dir.path().join("connector-bot-readonly-allows.json"), b"[").unwrap();
    assert_eq!(
        BotReadOnlyAllowStore::open(dir.path())
            .err()
            .map(|e| e.code()),
        Some("store_corrupt")
    );
}

/// Privilege elevation is a permission change: a classifier allow never sends it, under the
/// tool's own Auto review tier or the inherited default write tier.
#[test]
fn privilege_elevation_is_never_auto_allowed() {
    let (_dir, tiers, allows, _grants) = stores();
    let provenance = TurnProvenance::default();
    let peek = D5Peek::Unconstrained;
    let allow = AutoReviewOutcome::Allow;
    let held = ToolCallDecision::NeedsApproval {
        reason: "protected_action",
    };
    for tool in ["sudo", "enable_sudo", "sudoMode"] {
        assert_eq!(protected_action(tool, None), Some("permission"), "{tool}");
        tiers
            .set_tier(
                "slack",
                tool,
                Some(ToolApprovalTier::AutoReview),
                None,
                None,
                1,
            )
            .unwrap();
        let c = ctx(
            &tiers,
            &allows,
            &peek,
            tool,
            None,
            false,
            Some(&allow),
            &provenance,
        );
        assert_eq!(evaluate_tool_call(&c), held, "explicit {tool}");
        tiers.set_tier("slack", tool, None, None, None, 1).unwrap();
    }
    tiers
        .set_default_write_tier(Some(ToolApprovalTier::AutoReview))
        .unwrap();
    for tool in ["sudo", "enable_sudo", "sudoMode"] {
        let c = ctx(
            &tiers,
            &allows,
            &peek,
            tool,
            None,
            false,
            Some(&allow),
            &provenance,
        );
        assert_eq!(evaluate_tool_call(&c), held, "inherited {tool}");
    }
}

#[test]
fn credit_spend_confirmation_cannot_be_bypassed_by_auto_review_or_always_allow() {
    let (_dir, tiers, allows, _grants) = stores();
    let provenance = TurnProvenance::default();
    let allow = AutoReviewOutcome::Allow;

    // AlwaysAllow cannot be stored for a credit-spending tool.
    assert!(matches!(
        tiers.set_tier(
            "acme",
            "spend_credits",
            Some(ToolApprovalTier::AlwaysAllow),
            None,
            None,
            1,
        ),
        Err(ToolPolicyError::AlwaysAllowReadOnly)
    ));

    // Even when AutoReview says Allow (or no tier is set, simulating FullAccess), CreditSpendConfirmation
    // requires a valid single-use human receipt.
    tiers
        .set_tier(
            "acme",
            "spend_credits",
            Some(ToolApprovalTier::AutoReview),
            None,
            None,
            1,
        )
        .unwrap();
    let peek_no_receipt = D5Peek::HumanReceiptRequired {
        class: ExternalSendClassification::CreditSpendConfirmation,
        has_valid_receipt: false,
    };
    let c = ctx(
        &tiers,
        &allows,
        &peek_no_receipt,
        "spend_credits",
        None,
        false,
        Some(&allow),
        &provenance,
    );
    assert_eq!(
        evaluate_tool_call(&c),
        ToolCallDecision::NeedsApproval {
            reason: "credit_spend_confirmation"
        }
    );

    // With a matching one-shot receipt, it is allowed via AllowWithReceipt.
    let c_with_receipt = ctx(
        &tiers,
        &allows,
        &peek_no_receipt,
        "spend_credits",
        None,
        true,
        Some(&allow),
        &provenance,
    );
    assert_eq!(
        evaluate_tool_call(&c_with_receipt),
        ToolCallDecision::AllowWithReceipt
    );
}
