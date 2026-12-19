//! Lane W2-B12: external-action cards offer only the scopes the host allows, a decision with any
//! other scope is refused before the card is touched, and every approval is a single-use receipt
//! bound to the card's request id.

use goat2_contracts::{ApprovalDecisionScope, ConnectorApprovalPreview, ExternalActionClass};
use serde_json::json;

use crate::ConnectorService;
use crate::provenance::{ApprovalActor, ProvenanceApprovalError};

const NOW: i64 = 1_797_600_000_000;

fn card(
    svc: &ConnectorService,
    connector: &str,
    tool: &str,
    bot: Option<&str>,
    target: Option<&str>,
) -> ConnectorApprovalPreview {
    svc.register_external_action(
        connector,
        "work",
        bot,
        tool,
        &json!({"b": 2, "a": 1}),
        target,
        "sha256:payload",
        3,
        "needs_approval",
        None,
        &Default::default(),
        &|| false,
        NOW,
    )
    .expect("no receipt is live, so a card is registered")
}

fn parts(
    p: &ConnectorApprovalPreview,
) -> (
    String,
    String,
    goat2_contracts::RequestId,
    Vec<ApprovalDecisionScope>,
    ExternalActionClass,
) {
    match p {
        ConnectorApprovalPreview::ExternalAction {
            approval_id,
            approval_hash,
            request_id,
            allowed_scopes,
            action_class,
            ..
        } => (
            approval_id.clone(),
            approval_hash.clone(),
            request_id.clone(),
            allowed_scopes.clone(),
            *action_class,
        ),
        other => panic!("not an external action card: {other:?}"),
    }
}

#[test]
fn cards_offer_only_host_allowed_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let (_, _, _, scopes, class) = parts(&card(&svc, "notion", "list_pages", Some("bot_1"), None));
    assert_eq!(class, ExternalActionClass::ReadOnly);
    assert_eq!(
        scopes,
        vec![
            ApprovalDecisionScope::Once,
            ApprovalDecisionScope::AlwaysForThisBotReadOnly
        ]
    );
    // No bot: no per-bot scope.
    let (_, _, _, scopes, _) = parts(&card(&svc, "notion", "list_pages", None, None));
    assert_eq!(scopes, vec![ApprovalDecisionScope::Once]);
    // A write never offers "always".
    let (_, _, _, scopes, class) = parts(&card(&svc, "notion", "create_page", Some("bot_1"), None));
    assert_eq!(class, ExternalActionClass::Write);
    assert_eq!(scopes, vec![ApprovalDecisionScope::Once]);
    // An external send with an exact target offers the exact standing grant.
    let (_, _, _, scopes, class) = parts(&card(
        &svc,
        "slack",
        "post_message",
        Some("bot_1"),
        Some("#eng"),
    ));
    assert_eq!(class, ExternalActionClass::ExternalSend);
    assert_eq!(
        scopes,
        vec![
            ApprovalDecisionScope::Once,
            ApprovalDecisionScope::StandingGrantExact
        ]
    );
    // A high-risk one-shot action offers only once.
    let (_, _, _, scopes, class) = parts(&card(
        &svc,
        "stripe",
        "create_payment",
        Some("bot_1"),
        Some("acct_9"),
    ));
    assert_eq!(class, ExternalActionClass::HighRiskOneShot);
    assert_eq!(scopes, vec![ApprovalDecisionScope::Once]);
}

#[test]
fn unoffered_scope_is_refused_before_the_card_is_touched() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let write = card(&svc, "notion", "create_page", Some("bot_1"), None);
    let (id, hash, request_id, _, _) = parts(&write);
    for scope in [
        ApprovalDecisionScope::AlwaysForThisBotReadOnly,
        ApprovalDecisionScope::StandingGrantExact,
    ] {
        let err = svc
            .decide_approval_with_scope(
                ApprovalActor::AuthenticatedHuman,
                &id,
                &hash,
                true,
                NOW,
                scope,
            )
            .unwrap_err();
        assert!(
            matches!(err, ProvenanceApprovalError::ScopeNotOffered),
            "{scope:?}"
        );
    }
    // A deny never carries a scope.
    let err = svc
        .decide_approval_with_scope(
            ApprovalActor::AuthenticatedHuman,
            &id,
            &hash,
            false,
            NOW,
            ApprovalDecisionScope::StandingGrantExact,
        )
        .unwrap_err();
    assert!(matches!(err, ProvenanceApprovalError::ScopeNotOffered));
    // The card is still pending, no receipt, no allow, no grant.
    assert!(
        svc.approvals
            .list_pending(NOW)
            .iter()
            .any(|p| parts(p).0 == id)
    );
    assert!(
        svc.standing_grants
            .find_request_bound_receipt(
                "work",
                "notion",
                "create_page",
                "sha256:payload",
                3,
                Some(&request_id),
                NOW
            )
            .is_none()
    );
    assert!(svc.bot_read_only_allows.list().is_empty());
    assert!(svc.standing_grants.list_grants().is_empty());
    // An agent can never decide.
    assert!(matches!(
        svc.decide_approval_with_scope(
            ApprovalActor::Agent,
            &id,
            &hash,
            true,
            NOW,
            ApprovalDecisionScope::Once
        )
        .unwrap_err(),
        ProvenanceApprovalError::HumanApprovalRequired
    ));
}

#[test]
fn approve_once_issues_a_receipt_bound_to_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let (id, hash, request_id, _, _) =
        parts(&card(&svc, "notion", "create_page", Some("bot_1"), None));
    svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &id,
        &hash,
        true,
        NOW,
        ApprovalDecisionScope::Once,
    )
    .unwrap();
    let receipt = svc
        .standing_grants
        .find_request_bound_receipt(
            "work",
            "notion",
            "create_page",
            "sha256:payload",
            3,
            Some(&request_id),
            NOW,
        )
        .expect("receipt bound to the card's request");
    // Another request id cannot spend it; its own can, once.
    let other = goat2_contracts::RequestId::from("creq_other");
    assert!(!svc.standing_grants.consume_request_bound_receipt_atomic(
        &receipt.receipt_id,
        "work",
        "notion",
        "create_page",
        "sha256:payload",
        3,
        Some(&other),
        NOW
    ));
    assert!(svc.standing_grants.consume_request_bound_receipt_atomic(
        &receipt.receipt_id,
        "work",
        "notion",
        "create_page",
        "sha256:payload",
        3,
        Some(&request_id),
        NOW
    ));
    assert!(!svc.standing_grants.consume_request_bound_receipt_atomic(
        &receipt.receipt_id,
        "work",
        "notion",
        "create_page",
        "sha256:payload",
        3,
        Some(&request_id),
        NOW
    ));
    // Nothing "always" was created by a once approval.
    assert!(svc.bot_read_only_allows.list().is_empty());
    assert!(svc.standing_grants.list_grants().is_empty());
}

#[test]
fn approve_always_scopes_store_exact_records() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let (id, hash, request_id, _, _) =
        parts(&card(&svc, "notion", "list_pages", Some("bot_1"), None));
    svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &id,
        &hash,
        true,
        NOW,
        ApprovalDecisionScope::AlwaysForThisBotReadOnly,
    )
    .unwrap();
    assert_eq!(
        svc.bot_read_only_allows.list(),
        vec![goat2_contracts::BotReadOnlyAllowRecord {
            bot_id: "bot_1".into(),
            connector_id: "notion".into(),
            account_id: "work".into(),
            tool_name: "list_pages".into(),
        }]
    );
    assert!(
        svc.standing_grants
            .find_request_bound_receipt(
                "work",
                "notion",
                "list_pages",
                "sha256:payload",
                3,
                Some(&request_id),
                NOW
            )
            .is_some()
    );

    let (id, hash, _, _, _) = parts(&card(
        &svc,
        "slack",
        "post_message",
        Some("bot_1"),
        Some("#eng"),
    ));
    svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &id,
        &hash,
        true,
        NOW,
        ApprovalDecisionScope::StandingGrantExact,
    )
    .unwrap();
    let grants = svc.standing_grants.list_grants();
    assert_eq!(grants.len(), 1);
    assert_eq!(
        (
            grants[0].account_id.as_str(),
            grants[0].connector_id.as_str(),
            grants[0].action.as_str(),
            grants[0].recipient_or_target.as_str()
        ),
        ("work", "slack", "post_message", "#eng")
    );
    assert!(
        svc.standing_grants
            .matches_standing_grant("work", "slack", "post_message", "#eng")
    );
    assert!(!svc.standing_grants.matches_standing_grant(
        "work",
        "slack",
        "post_message",
        "#general"
    ));
}

#[test]
fn tier_route_rules() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    use goat2_contracts::ToolApprovalTier as T;
    assert_eq!(
        svc.set_tool_tier("notion", "create_page", Some(T::AlwaysAllow))
            .unwrap_err()
            .code(),
        "always_allow_read_only"
    );
    assert_eq!(
        svc.set_tool_tier("slack", "post_message", Some(T::AlwaysAllow))
            .unwrap_err()
            .code(),
        "always_allow_read_only"
    );
    assert_eq!(
        svc.set_tool_tier("stripe", "get_payment", Some(T::AlwaysAllow))
            .unwrap_err()
            .code(),
        "always_allow_read_only"
    );
    assert_eq!(
        svc.set_tool_tier("notion", "list_*", Some(T::Blocked))
            .unwrap_err()
            .code(),
        "wildcard_forbidden"
    );
    assert_eq!(
        svc.set_tool_tier("bad id!", "list_pages", Some(T::Blocked))
            .unwrap_err()
            .code(),
        "invalid_field"
    );
    svc.set_tool_tier("notion", "list_pages", Some(T::AlwaysAllow))
        .unwrap();
    svc.set_tool_tier("notion", "create_page", Some(T::Blocked))
        .unwrap();
    let snap = svc.snapshot("local".into(), true, None);
    assert_eq!(snap.tool_tiers.len(), 2);
    svc.set_tool_tier("notion", "create_page", None).unwrap();
    assert_eq!(svc.tool_tiers.tier_for("notion", "create_page"), None);
    // Survives a reopen (persisted).
    drop(svc);
    let svc = ConnectorService::open(dir.path()).unwrap();
    assert_eq!(
        svc.tool_tiers.tier_for("notion", "list_pages"),
        Some(T::AlwaysAllow)
    );
}

#[test]
fn offered_scopes_follow_the_effective_policy() {
    use goat2_contracts::ToolApprovalTier as T;
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    // Ask every time on a read tool: the bot's own allow is offered (it beats Ask for that bot).
    svc.set_tool_tier("notion", "list_pages", Some(T::NeedsApproval))
        .unwrap();
    let (_, _, _, scopes, _) = parts(&card(&svc, "notion", "list_pages", Some("bot_1"), None));
    assert_eq!(
        scopes,
        vec![
            ApprovalDecisionScope::Once,
            ApprovalDecisionScope::AlwaysForThisBotReadOnly
        ]
    );
    // An external send under its own tier, or under the default write tier: a standing grant
    // would not be honoured, so it is not offered.
    svc.set_tool_tier("slack", "post_message", Some(T::NeedsApproval))
        .unwrap();
    let (_, _, _, scopes, _) = parts(&card(
        &svc,
        "slack",
        "post_message",
        Some("bot_1"),
        Some("#eng"),
    ));
    assert_eq!(scopes, vec![ApprovalDecisionScope::Once]);
    svc.set_tool_tier("slack", "post_message", None).unwrap();
    svc.tool_tiers
        .set_default_write_tier(Some(T::NeedsApproval))
        .unwrap();
    let (_, _, _, scopes, _) = parts(&card(
        &svc,
        "slack",
        "post_message",
        Some("bot_1"),
        Some("#eng"),
    ));
    assert_eq!(scopes, vec![ApprovalDecisionScope::Once]);
    svc.tool_tiers.set_default_write_tier(None).unwrap();
    let (_, _, _, scopes, _) = parts(&card(
        &svc,
        "slack",
        "post_message",
        Some("bot_1"),
        Some("#eng"),
    ));
    assert_eq!(
        scopes,
        vec![
            ApprovalDecisionScope::Once,
            ApprovalDecisionScope::StandingGrantExact
        ]
    );
}

#[test]
fn a_bot_allow_beats_ask_but_never_block() {
    use crate::policy::D5Peek;
    use crate::provenance::TurnProvenance;
    use crate::tool_policy::{ToolCallContext, effective_approval_tier};
    use goat2_contracts::ToolApprovalTier as T;
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    svc.bot_read_only_allows
        .add(
            goat2_contracts::BotReadOnlyAllowRecord {
                bot_id: "bot_1".into(),
                connector_id: "notion".into(),
                account_id: "work".into(),
                tool_name: "list_pages".into(),
            },
            None,
            None,
        )
        .unwrap();
    let peek = D5Peek::Unconstrained;
    let provenance = TurnProvenance::default();
    let ctx = |bot: Option<&'static str>| ToolCallContext {
        connector_id: "notion",
        upstream_url: None,
        catalog_preset_id: None,
        account_id: "work",
        bot_id: bot,
        tool_name: "list_pages",
        destructive_hint: None,
        peek: &peek,
        matching_receipt: false,
        tiers: &svc.tool_tiers,
        allows: &svc.bot_read_only_allows,
        provenance: &provenance,
        auto_review: None,
    };
    svc.set_tool_tier("notion", "list_pages", Some(T::NeedsApproval))
        .unwrap();
    assert_eq!(
        effective_approval_tier(&ctx(Some("bot_1"))),
        Some(T::AlwaysAllow)
    );
    assert_eq!(
        effective_approval_tier(&ctx(Some("bot_2"))),
        Some(T::NeedsApproval)
    );
    assert_eq!(effective_approval_tier(&ctx(None)), Some(T::NeedsApproval));
    svc.set_tool_tier("notion", "list_pages", Some(T::Blocked))
        .unwrap();
    assert_eq!(
        effective_approval_tier(&ctx(Some("bot_1"))),
        Some(T::Blocked)
    );
}

/// Replaces a store file with a directory, so its next write fails (rename onto a directory).
fn break_store_file(dir: &std::path::Path, name: &str) {
    let path = dir.join(name);
    let _ = std::fs::remove_file(&path);
    std::fs::create_dir_all(&path).unwrap();
}

fn heal_store_file(dir: &std::path::Path, name: &str) {
    std::fs::remove_dir_all(dir.join(name)).unwrap();
}

#[test]
fn a_failed_allow_write_leaves_no_receipt_and_the_card_pending() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let (id, hash, request_id, _, _) =
        parts(&card(&svc, "notion", "list_pages", Some("bot_1"), None));
    break_store_file(dir.path(), "connector-bot-readonly-allows.json");
    let err = svc
        .decide_approval_with_scope(
            ApprovalActor::AuthenticatedHuman,
            &id,
            &hash,
            true,
            NOW,
            ApprovalDecisionScope::AlwaysForThisBotReadOnly,
        )
        .unwrap_err();
    assert!(
        matches!(err, ProvenanceApprovalError::PersistenceFailed(_)),
        "{err:?}"
    );
    assert!(
        svc.standing_grants
            .find_request_bound_receipt(
                "work",
                "notion",
                "list_pages",
                "sha256:payload",
                3,
                Some(&request_id),
                NOW
            )
            .is_none(),
        "receipt rolled back"
    );
    assert!(svc.bot_read_only_allows.list().is_empty());
    assert!(
        svc.approvals
            .list_pending(NOW)
            .iter()
            .any(|p| parts(p).0 == id),
        "card still pending"
    );
    // Once the file can be written again the same card is approved whole.
    heal_store_file(dir.path(), "connector-bot-readonly-allows.json");
    svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &id,
        &hash,
        true,
        NOW,
        ApprovalDecisionScope::AlwaysForThisBotReadOnly,
    )
    .unwrap();
    assert_eq!(svc.bot_read_only_allows.list().len(), 1);
    assert!(
        svc.standing_grants
            .find_request_bound_receipt(
                "work",
                "notion",
                "list_pages",
                "sha256:payload",
                3,
                Some(&request_id),
                NOW
            )
            .is_some()
    );
}

#[test]
fn a_failed_grant_write_leaves_neither_grant_nor_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let (id, hash, request_id, _, _) = parts(&card(
        &svc,
        "slack",
        "post_message",
        Some("bot_1"),
        Some("#eng"),
    ));
    break_store_file(dir.path(), "connector-standing-grants.json");
    let err = svc
        .decide_approval_with_scope(
            ApprovalActor::AuthenticatedHuman,
            &id,
            &hash,
            true,
            NOW,
            ApprovalDecisionScope::StandingGrantExact,
        )
        .unwrap_err();
    assert!(
        matches!(err, ProvenanceApprovalError::PersistenceFailed(_)),
        "{err:?}"
    );
    assert!(
        svc.standing_grants.list_grants().is_empty(),
        "grant rolled back in memory"
    );
    assert!(
        svc.standing_grants
            .find_request_bound_receipt(
                "work",
                "slack",
                "post_message",
                "sha256:payload",
                3,
                Some(&request_id),
                NOW
            )
            .is_none()
    );
    assert!(
        svc.approvals
            .list_pending(NOW)
            .iter()
            .any(|p| parts(p).0 == id)
    );
    // A failed once approval changes nothing either.
    let err = svc
        .decide_approval_with_scope(
            ApprovalActor::AuthenticatedHuman,
            &id,
            &hash,
            true,
            NOW,
            ApprovalDecisionScope::Once,
        )
        .unwrap_err();
    assert!(matches!(err, ProvenanceApprovalError::PersistenceFailed(_)));
    heal_store_file(dir.path(), "connector-standing-grants.json");
    svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &id,
        &hash,
        true,
        NOW,
        ApprovalDecisionScope::StandingGrantExact,
    )
    .unwrap();
    assert_eq!(svc.standing_grants.list_grants().len(), 1);
    assert!(
        svc.standing_grants
            .find_request_bound_receipt(
                "work",
                "slack",
                "post_message",
                "sha256:payload",
                3,
                Some(&request_id),
                NOW
            )
            .is_some()
    );
}

#[test]
fn a_person_receipt_beats_an_auto_review_escalation_but_not_a_block() {
    use crate::auto_review::AutoReviewOutcome;
    use crate::policy::D5Peek;
    use crate::provenance::TurnProvenance;
    use crate::tool_policy::{ToolCallContext, ToolCallDecision, evaluate_tool_call};
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    svc.set_tool_tier(
        "slack",
        "post_message",
        Some(goat2_contracts::ToolApprovalTier::AutoReview),
    )
    .unwrap();
    let peek = D5Peek::ConsentRequired {
        standing_grant_matches: false,
        has_valid_receipt: false,
    };
    let provenance = TurnProvenance::default();
    let escalate = AutoReviewOutcome::Escalate {
        reason: "untrusted_provenance".into(),
    };
    let block = AutoReviewOutcome::Block {
        reason: "no".into(),
    };
    let ctx = |receipt: bool, review: &'static AutoReviewOutcome| ToolCallContext {
        connector_id: "slack",
        upstream_url: None,
        catalog_preset_id: None,
        account_id: "work",
        bot_id: None,
        tool_name: "post_message",
        destructive_hint: None,
        peek: Box::leak(Box::new(peek.clone())),
        matching_receipt: receipt,
        tiers: &svc.tool_tiers,
        allows: &svc.bot_read_only_allows,
        provenance: Box::leak(Box::new(provenance.clone())),
        auto_review: Some(review),
    };
    let escalate: &'static AutoReviewOutcome = Box::leak(Box::new(escalate));
    let block: &'static AutoReviewOutcome = Box::leak(Box::new(block));
    assert_eq!(
        evaluate_tool_call(&ctx(true, escalate)),
        ToolCallDecision::AllowWithReceipt
    );
    assert!(matches!(
        evaluate_tool_call(&ctx(false, escalate)),
        ToolCallDecision::NeedsApproval { .. }
    ));
    assert!(matches!(
        evaluate_tool_call(&ctx(true, block)),
        ToolCallDecision::Deny {
            code: "auto_review_blocked",
            ..
        }
    ));
}

/// The race a concurrent retry hits: the gateway found no receipt, then the person approved the
/// open card, then the gateway registers its hold. No second card may appear while the first
/// card's receipt is unspent.
#[test]
fn a_hold_racing_the_approval_of_its_identical_card_publishes_no_second_card() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let origin = goat2_contracts::ApprovalOrigin {
        thread_id: goat2_contracts::ThreadId::from("thr-race"),
        parent_thread_id: None,
        bot_name: None,
        role: None,
        depth: 0,
    };
    let args = json!({"title": "Same"});
    let live = || {
        !svc.standing_grants
            .find_request_bound_receipts(
                "thr-race",
                "work",
                "notion",
                "create_page",
                "sha256:same",
                3,
                NOW,
            )
            .is_empty()
    };
    let hold = |svc: &ConnectorService| {
        svc.register_external_action(
            "notion",
            "work",
            None,
            "create_page",
            &args,
            None,
            "sha256:same",
            3,
            "needs_approval",
            Some(origin.clone()),
            &Default::default(),
            &live,
            NOW,
        )
    };
    let first = hold(&svc).expect("first hold opens a card");
    // A retry before the decision gets the same card back.
    assert_eq!(hold(&svc), Some(first.clone()));
    let (id, hash, request_id, _, _) = parts(&first);
    svc.decide_approval_with_scope(
        ApprovalActor::AuthenticatedHuman,
        &id,
        &hash,
        true,
        NOW,
        ApprovalDecisionScope::Once,
    )
    .unwrap();
    assert!(live(), "the approval left one unspent receipt");
    // The retry's delayed registration: no card while that receipt is live.
    assert_eq!(hold(&svc), None);
    let open = svc
        .approvals
        .list_pending(NOW)
        .into_iter()
        .filter(|p| matches!(p, ConnectorApprovalPreview::ExternalAction { tool_name, .. } if tool_name == "create_page"))
        .count();
    assert_eq!(open, 0);
    let receipts = svc.standing_grants.find_request_bound_receipts(
        "thr-race",
        "work",
        "notion",
        "create_page",
        "sha256:same",
        3,
        NOW,
    );
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].request_id.as_ref(), Some(&request_id));
}
