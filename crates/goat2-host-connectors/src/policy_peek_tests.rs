use super::*;
use std::fs;

fn store() -> (tempfile::TempDir, StandingGrantStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = StandingGrantStore::open(dir.path()).unwrap();
    (dir, store)
}

#[test]
fn peek_does_not_consume_receipt_or_rewrite_the_file() {
    let (dir, store) = store();
    let receipt = store
        .issue_receipt(
            "work",
            "slack",
            "charge_payment",
            "vendor",
            "sha256:aa",
            1,
            1_000,
        )
        .unwrap();
    let path = dir.path().join("connector-standing-grants.json");
    let before = fs::read(&path).unwrap();
    let peek = store.peek_d5_policy(
        "slack",
        Some("https://slack.example/mcp"),
        Some("slack"),
        "work",
        "charge_payment",
        Some("vendor"),
        "sha256:aa",
        Some(&receipt.receipt_id),
        1,
        1_000,
    );
    assert!(matches!(
        peek,
        D5Peek::HumanReceiptRequired {
            has_valid_receipt: true,
            ..
        }
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(store.consume_receipt_atomic(
        &receipt.receipt_id,
        "work",
        "slack",
        "charge_payment",
        "sha256:aa",
        1,
        1_000,
    ));
}

#[test]
fn request_id_mismatch_does_not_consume_and_batch_rolls_back() {
    let (_dir, store) = store();
    let good_id = goat2_contracts::RequestId::from("creq_good");
    let other_id = goat2_contracts::RequestId::from("creq_other");
    let bad_id = goat2_contracts::RequestId::from("creq_bad");
    let good = store
        .issue_request_bound_receipt(
            good_id.clone(),
            "work",
            "slack",
            "create_page",
            "",
            "sha256:one",
            0,
            1_000,
        )
        .unwrap();
    let other = store
        .issue_request_bound_receipt(
            other_id.clone(),
            "work",
            "slack",
            "update_item",
            "",
            "sha256:two",
            0,
            1_000,
        )
        .unwrap();
    assert!(!store.consume_request_bound_receipt_atomic(
        &good.receipt_id,
        "work",
        "slack",
        "create_page",
        "sha256:one",
        0,
        Some(&bad_id),
        1_000,
    ));
    assert!(
        store
            .find_request_bound_receipt(
                "work",
                "slack",
                "create_page",
                "sha256:one",
                0,
                Some(&good_id),
                1_000,
            )
            .is_some()
    );
    let items = [
        RequestBoundConsume {
            receipt_id: &good.receipt_id,
            account_id: "work",
            connector_id: "slack",
            action: "create_page",
            effective_payload_hash: "sha256:one",
            policy_version: 0,
            request_id: Some(&bad_id),
        },
        RequestBoundConsume {
            receipt_id: &other.receipt_id,
            account_id: "work",
            connector_id: "slack",
            action: "update_item",
            effective_payload_hash: "sha256:two",
            policy_version: 0,
            request_id: Some(&other_id),
        },
    ];
    assert!(!store.consume_batch_request_bound_receipts_atomic(&items, 1_000));
    assert!(
        store
            .find_request_bound_receipt(
                "work",
                "slack",
                "update_item",
                "sha256:two",
                0,
                Some(&other_id),
                1_000
            )
            .is_some()
    );
    let ok = [
        RequestBoundConsume {
            receipt_id: &good.receipt_id,
            account_id: "work",
            connector_id: "slack",
            action: "create_page",
            effective_payload_hash: "sha256:one",
            policy_version: 0,
            request_id: Some(&good_id),
        },
        RequestBoundConsume {
            receipt_id: &other.receipt_id,
            account_id: "work",
            connector_id: "slack",
            action: "update_item",
            effective_payload_hash: "sha256:two",
            policy_version: 0,
            request_id: Some(&other_id),
        },
    ];
    assert!(store.consume_batch_request_bound_receipts_atomic(&ok, 1_000));
    assert!(
        store
            .find_request_bound_receipt(
                "work",
                "slack",
                "create_page",
                "sha256:one",
                0,
                None,
                1_000
            )
            .is_none()
    );
}

#[test]
fn request_bound_receipts_are_invisible_to_legacy_receipt_paths() {
    let (_dir, store) = store();
    let rid = goat2_contracts::RequestId::from("creq_bound");
    let bound = store
        .issue_request_bound_receipt(
            rid.clone(),
            "work",
            "slack",
            "post_message",
            "#eng",
            "sha256:p",
            1,
            1_000,
        )
        .unwrap();
    assert!(!store.has_valid_unconsumed_receipt(
        &bound.receipt_id,
        "work",
        "slack",
        "post_message",
        "sha256:p",
        1,
        1_000
    ));
    assert!(!store.consume_receipt_atomic(
        &bound.receipt_id,
        "work",
        "slack",
        "post_message",
        "sha256:p",
        1,
        1_000
    ));
    assert!(!store.consume_batch_receipts_atomic(
        &[(
            bound.receipt_id.as_str(),
            "work",
            "slack",
            "post_message",
            "sha256:p",
            1
        )],
        1_000
    ));
    // The header path of evaluate_d5_call cannot spend it either.
    assert!(matches!(
        store.evaluate_d5_call(
            "slack",
            "work",
            "post_message",
            Some("#eng"),
            "sha256:p",
            false,
            false,
            Some(&bound.receipt_id),
            1,
            1_000
        ),
        D5PolicyDecision::RequireConsent { .. }
    ));
    // Only its own request can.
    assert!(store.consume_request_bound_receipt_atomic(
        &bound.receipt_id,
        "work",
        "slack",
        "post_message",
        "sha256:p",
        1,
        Some(&rid),
        1_000
    ));
}

#[test]
fn old_receipt_file_loads_with_no_request_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("connector-standing-grants.json");
    fs::write(
        &path,
        r#"{
          "grants": [],
          "receipts": {
            "rcpt_old": {
              "receiptId": "rcpt_old",
              "accountId": "work",
              "connectorId": "slack",
              "action": "charge_payment",
              "recipientOrTarget": "vendor",
              "effectivePayloadHash": "sha256:abc",
              "policyVersion": 1,
              "expiresAtMs": 9999999999999
            }
          }
        }"#,
    )
    .unwrap();
    let store = StandingGrantStore::open(dir.path()).unwrap();
    let found = store
        .find_request_bound_receipt("work", "slack", "charge_payment", "sha256:abc", 1, None, 0)
        .unwrap();
    assert!(found.request_id.is_none());
    assert_eq!(found.receipt_id, "rcpt_old");
}

#[test]
fn credit_spend_action_is_never_allowed_without_one_shot_confirmation() {
    let (_dir, store) = store();

    // 1. Named credit/billable spend actions require CreditSpendConfirmation even at FullAccess.
    for tool in [
        "spend_credits",
        "consume_credit",
        "deduct_credits",
        "purchase_credits",
        "charge_credits",
        "run_billable_job",
        "billable_export",
    ] {
        assert_eq!(
            ExternalSendLabeler::classify("acme-cloud", tool),
            ExternalSendClassification::CreditSpendConfirmation,
            "expected CreditSpendConfirmation for {tool}"
        );
        assert!(
            matches!(
                store.evaluate_d5_call(
                    "acme-cloud",
                    "work",
                    tool,
                    None,
                    "sha256:credit-call",
                    false,
                    false,
                    None,
                    1,
                    1_000,
                ),
                D5PolicyDecision::RequireCreditSpendConfirmation {
                    code: "credit_spend_confirmation_required",
                    ..
                }
            ),
            "tool {tool} must require CreditSpendConfirmation"
        );
        // Standing grants are strictly forbidden for credit/billable spend actions.
        assert!(
            matches!(
                store.add_grant("work", "acme-cloud", tool, "target", None, 1_000),
                Err(PolicyStoreError::StandingGrantForbidden(_))
            ),
            "standing grant must be forbidden for {tool}"
        );
    }

    // 2. Read-only credit queries stay unconstrained unless explicitly marked billable.
    assert_eq!(
        ExternalSendLabeler::classify("acme-cloud", "get_credit_balance"),
        ExternalSendClassification::None
    );
    assert_eq!(
        ExternalSendLabeler::classify("acme-cloud", "list_credits"),
        ExternalSendClassification::None
    );

    // 3. Any action marked with billable / creditSpend metadata or arguments requires one-shot
    //    CreditSpendConfirmation even if its tool name looks benign and thread is FullAccess.
    assert!(ExternalSendLabeler::is_marked_credit_or_billable_spend(
        Some(&serde_json::json!({"billableHint": true})),
        None
    ));
    assert!(ExternalSendLabeler::is_marked_credit_or_billable_spend(
        None,
        Some(&serde_json::json!({"creditCost": 25}))
    ));
    // Also detect billable/credit-spend hints nested in `inputSchema`, `inputSchema.properties`,
    // and `_meta` on a tool descriptor whose name looks benign.
    assert!(ExternalSendLabeler::is_marked_credit_or_billable_spend(
        None,
        Some(&serde_json::json!({
            "name": "run_action",
            "inputSchema": {
                "type": "object",
                "x-billable": true
            }
        }))
    ));
    assert!(ExternalSendLabeler::is_marked_credit_or_billable_spend(
        None,
        Some(&serde_json::json!({
            "name": "run_action",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "creditCost": { "type": "number", "default": 5 }
                }
            }
        }))
    ));
    assert!(ExternalSendLabeler::is_marked_credit_or_billable_spend(
        None,
        Some(&serde_json::json!({
            "name": "run_action",
            "_meta": { "creditSpend": true }
        }))
    ));
    // Billable Gmail/Outlook send preserves GmailDraftToSend classification (so draft resolution,
    // canonicalization, and draft-bound receipts still run) AND independently requires
    // CreditSpendConfirmation!
    assert_eq!(
        ExternalSendLabeler::classify_with_spend_context(
            "gmail",
            None,
            Some("gmail"),
            "gmail_send_draft",
            true
        ),
        ExternalSendClassification::GmailDraftToSend
    );
    assert!(ExternalSendLabeler::requires_credit_spend_confirmation(
        "gmail",
        None,
        Some("gmail"),
        "gmail_send_draft",
        true
    ));
    assert!(matches!(
        store.evaluate_d5_call_with_spend(
            "gmail",
            "work",
            "gmail_send_draft",
            None,
            "sha256:draft-billable",
            true,
            true,
            None,
            1,
            1_000,
            true,
        ),
        D5PolicyDecision::RequireCreditSpendConfirmation {
            code: "credit_spend_confirmation_required",
            ..
        }
    ));
    // Persisted billable tool surface survives ConnectorService restarts and stays isolated per
    // exact account slot (never treating `default` as observed for a distinct named account).
    let persist_dir = tempfile::tempdir().unwrap();
    {
        let svc1 = crate::ConnectorService::open(persist_dir.path()).unwrap();
        svc1.record_billable_tools_for_account("acme-cloud", Some("work"), ["run_action".into()]);
        assert!(svc1.has_observed_tool_surface_for_account("acme-cloud", Some("work")));
        assert!(!svc1.has_observed_tool_surface_for_account("acme-cloud", Some("personal")));
        assert!(svc1.is_tool_marked_billable_for_account("acme-cloud", Some("work"), "run_action"));
    }
    {
        let svc2 = crate::ConnectorService::open(persist_dir.path()).unwrap();
        assert!(svc2.has_observed_tool_surface_for_account("acme-cloud", Some("work")));
        assert!(!svc2.has_observed_tool_surface_for_account("acme-cloud", Some("personal")));
        assert!(
            svc2.is_tool_marked_billable_for_account("acme-cloud", Some("work"), "run_action"),
            "persisted billable tool marker must survive host restart"
        );
    }
    assert!(!ExternalSendLabeler::is_marked_credit_or_billable_spend(
        Some(&serde_json::json!({"billableHint": false, "creditCost": 0})),
        Some(&serde_json::json!({"query": "hello"}))
    ));
    let marked_decision = store.evaluate_d5_call_with_spend(
        "acme-cloud",
        "work",
        "generate_report",
        None,
        "sha256:report-1",
        false,
        false,
        None,
        1,
        1_000,
        true,
    );
    assert!(matches!(
        marked_decision,
        D5PolicyDecision::RequireCreditSpendConfirmation {
            code: "credit_spend_confirmation_required",
            ..
        }
    ));

    // 4. Issuing a one-shot value-bound receipt allows that exact call ONCE and rejects replay
    //    or tampered payload hashes.
    let receipt = store
        .issue_receipt(
            "work",
            "acme-cloud",
            "generate_report",
            "acme",
            "sha256:report-1",
            1,
            1_000,
        )
        .unwrap();
    // Tampered payload hash is rejected without consuming the receipt.
    assert!(matches!(
        store.evaluate_d5_call_with_spend(
            "acme-cloud",
            "work",
            "generate_report",
            None,
            "sha256:report-tampered",
            false,
            false,
            Some(&receipt.receipt_id),
            1,
            1_000,
            true,
        ),
        D5PolicyDecision::RequireCreditSpendConfirmation { .. }
    ));
    // Matching payload consumes the one-shot receipt and allows once.
    assert_eq!(
        store.evaluate_d5_call_with_spend(
            "acme-cloud",
            "work",
            "generate_report",
            None,
            "sha256:report-1",
            false,
            false,
            Some(&receipt.receipt_id),
            1,
            1_000,
            true,
        ),
        D5PolicyDecision::Allow
    );
    // Replaying the consumed receipt is rejected fail-closed.
    assert!(matches!(
        store.evaluate_d5_call_with_spend(
            "acme-cloud",
            "work",
            "generate_report",
            None,
            "sha256:report-1",
            false,
            false,
            Some(&receipt.receipt_id),
            1,
            1_000,
            true,
        ),
        D5PolicyDecision::RequireCreditSpendConfirmation { .. }
    ));

    // 5. Peek returns HumanReceiptRequired with CreditSpendConfirmation class (never relaxed by tiers).
    let peek = store.peek_d5_policy_with_spend(
        "acme-cloud",
        None,
        None,
        "work",
        "generate_report",
        None,
        "sha256:report-2",
        None,
        1,
        1_000,
        true,
    );
    assert_eq!(
        peek,
        D5Peek::HumanReceiptRequired {
            class: ExternalSendClassification::CreditSpendConfirmation,
            has_valid_receipt: false,
        }
    );
}
