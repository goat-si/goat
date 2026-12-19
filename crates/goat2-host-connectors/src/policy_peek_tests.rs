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
