use std::collections::BTreeMap;

use goat2_contracts::{BotId, RuntimeMode};

use super::*;

fn card(
    bot_id: &str,
    request_kind: &str,
    action: &str,
    target: &str,
    qualifiers: &[(&str, &str)],
) -> ApprovalCardIdentity {
    ApprovalCardIdentity {
        bot_id: BotId::from(bot_id),
        request_kind: request_kind.to_owned(),
        action: action.to_owned(),
        target: target.to_owned(),
        qualifiers: qualifiers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    }
}

fn permissive_policy() -> LiveApprovalPolicy {
    LiveApprovalPolicy {
        settings_authoritative: true,
        always_ask: false,
        plan_mode: false,
        bot_archived: false,
        bot_exists: true,
    }
}

#[test]
fn rejects_wildcards_multiline_control_and_generic_cards() {
    let dir = tempfile::tempdir().unwrap();

    // Wildcards and glob tokens are strictly refused in action, target, kind, and qualifiers.
    for wildcard_card in [
        card("bot_a", "approval", "github.comment", "acme/*", &[]),
        card("bot_a", "approval", "github.*", "acme/repo", &[]),
        card("bot_a", "approval", "github.comment", "acme/repo?", &[]),
        card("bot_a", "approval", "github.comment", "acme/[ab]", &[]),
        card(
            "bot_a",
            "approval",
            "github.comment",
            "acme/repo",
            &[("branch", "release-*")],
        ),
    ] {
        assert!(
            matches!(
                validate_identity(&wildcard_card),
                Err(RuleValidationError::WildcardNotAllowed(_))
            ),
            "expected wildcard rejection for {wildcard_card:?}"
        );
        assert!(create_rule_at(dir.path(), wildcard_card, 1_000, None).is_err());
    }

    // Multiline, NUL, and Unicode line/bidi spoof characters are rejected.
    for multiline_card in [
        card("bot_a", "approval", "github.comment", "acme/repo\nevil", &[]),
        card("bot_a", "approval", "github.comment", "acme/repo\revil", &[]),
        card(
            "bot_a",
            "approval",
            "github.comment",
            "acme/repo",
            &[("env", "prod\noverride")],
        ),
        card("bot_a", "approval", "github.comment", "acme/repo\u{202E}x", &[]),
    ] {
        assert!(
            matches!(
                validate_identity(&multiline_card),
                Err(RuleValidationError::MultilineOrControlNotAllowed(_))
            ),
            "expected multiline/control rejection for {multiline_card:?}"
        );
    }

    // Generic cards and sensitive/reserved request kinds are rejected.
    for generic in [
        card("bot_a", "approval", "approve", "acme/repo", &[]),
        card("bot_a", "approval", "github.comment", "all", &[]),
        card("bot_a", "approval", "github.comment", "default", &[]),
        card("bot_a", "secret", "vault.read", "stripe-prod", &[]),
        card("bot_a", "signin", "oauth.login", "github.com", &[]),
        card("bot_a", "approval", "escalation_abc", "acme/repo", &[]),
    ] {
        assert!(
            validate_identity(&generic).is_err(),
            "expected generic/disallowed rejection for {generic:?}"
        );
    }
}

#[test]
fn exact_match_rule_auto_approves_masks_audit_and_auto_pauses_on_always_ask() {
    let dir = tempfile::tempdir().unwrap();
    let bot_id = BotId::from("bot_alpha");
    let secret_target = "https://alice:s3cr3t-token-99@api.acme.internal/v1/deploy";
    let exact = card(
        "bot_alpha",
        "approval",
        "webhook.trigger",
        secret_target,
        &[("env", "staging")],
    );
    let created = create_rule_at(dir.path(), exact.clone(), 1_000, None).unwrap();
    assert_eq!(created.version, 1);

    // Exact match succeeds and masks the target in audit logs.
    let decision =
        evaluate_pre_dispatch_with_policy(dir.path(), permissive_policy(), &exact, 2_000, None);
    let masked = match decision {
        PreDispatchDecision::AutoApprove {
            rule_id,
            masked_target,
            ..
        } => {
            assert_eq!(rule_id, created.id);
            masked_target
        }
        other => panic!("expected AutoApprove, got {other:?}"),
    };
    assert!(!masked.contains("s3cr3t-token-99"));
    assert!(!masked.contains("api.acme.internal"));
    assert!(masked.starts_with("https://***[masked:"));

    // Audit log file on disk never contains the raw target or credentials.
    let raw_audit =
        std::fs::read_to_string(audit::audit_log_path(dir.path(), &bot_id).unwrap()).unwrap();
    assert!(!raw_audit.contains("s3cr3t-token-99"));
    assert!(!raw_audit.contains("api.acme.internal"));
    let entries = read_audit_entries(dir.path(), &bot_id).unwrap();
    assert!(entries.iter().any(|e| e.outcome == RuleAuditOutcome::AutoApproved));

    // Any difference in qualifiers or target fails exact match.
    let different_qualifier = card(
        "bot_alpha",
        "approval",
        "webhook.trigger",
        secret_target,
        &[("env", "production")],
    );
    assert_eq!(
        evaluate_pre_dispatch_with_policy(
            dir.path(),
            permissive_policy(),
            &different_qualifier,
            2_500,
            None,
        ),
        PreDispatchDecision::Ask(AskReason::NoActiveMatch)
    );

    // Switching live policy to Always-Ask disables matches and durably auto-pauses active rules.
    let always_ask = LiveApprovalPolicy {
        always_ask: true,
        ..permissive_policy()
    };
    assert_eq!(
        evaluate_pre_dispatch_with_policy(dir.path(), always_ask, &exact, 3_000, None),
        PreDispatchDecision::Ask(AskReason::PolicyAlwaysAskRulesPaused { paused_count: 1 })
    );

    // Switching policy back does NOT auto-resume paused rules until explicit human resume.
    assert_eq!(
        evaluate_pre_dispatch_with_policy(dir.path(), permissive_policy(), &exact, 4_000, None),
        PreDispatchDecision::Ask(AskReason::NoActiveMatch)
    );
    let stored = store::load_rules_file(dir.path(), &bot_id).unwrap();
    assert_eq!(
        stored.rules[0].status,
        RuleStatus::Paused {
            reason: PauseReason::PolicySwitchedToAlwaysAsk,
            paused_at_ms: 3_000,
        }
    );

    // Explicit human resume restores exact-match approval.
    let resumed =
        set_rule_paused_at(dir.path(), &bot_id, &created.id, false, 5_000, None).unwrap();
    assert_eq!(resumed.status, RuleStatus::Active);
    assert!(matches!(
        evaluate_pre_dispatch_with_policy(dir.path(), permissive_policy(), &exact, 6_000, None),
        PreDispatchDecision::AutoApprove { .. }
    ));
}

#[test]
fn store_fails_closed_on_unknown_schema_or_tampered_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let bot_id = BotId::from("bot_beta");
    let exact = card("bot_beta", "approval", "deploy.staging", "svc-payments", &[]);
    create_rule_at(dir.path(), exact.clone(), 1_000, None).unwrap();

    // Tampered fingerprint on disk causes fail-closed Ask without overwriting file.
    let path = store::store_path(dir.path(), &bot_id).unwrap();
    let mut file: BotApprovalRulesFile =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    file.rules[0].fingerprint = "sha256:0000000000000000".to_owned();
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    assert!(matches!(
        evaluate_pre_dispatch_with_policy(dir.path(), permissive_policy(), &exact, 2_000, None),
        PreDispatchDecision::Ask(AskReason::StoreUnreadable(_))
    ));

    // Newer unknown schema version fails closed.
    let future_json = r#"{"schemaVersion":99,"botId":"bot_beta","rules":[]}"#;
    std::fs::write(&path, future_json).unwrap();
    assert!(matches!(
        evaluate_pre_dispatch_with_policy(dir.path(), permissive_policy(), &exact, 3_000, None),
        PreDispatchDecision::Ask(AskReason::StoreUnreadable(_))
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), future_json);
}

#[tokio::test]
async fn live_host_settings_reread_auto_pauses_rules_when_final_confirm_turns_on() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut opts = crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let bot_id = crate::api::WsHost::bots(&host)
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .map(|b| b.bot_id)
        .unwrap_or_else(|| BotId::from("goat"));
    let exact = ApprovalCardIdentity {
        bot_id: bot_id.clone(),
        request_kind: "approval".into(),
        action: "repo.label".into(),
        target: "acme/goat".into(),
        qualifiers: BTreeMap::new(),
    };
    let created = create_rule(&host, exact.clone(), 1_000).unwrap();
    assert!(matches!(
        evaluate_pre_dispatch(&host, None, &exact, 2_000),
        PreDispatchDecision::AutoApprove { .. }
    ));

    // Flip live host settings to Always-Ask (`final_confirm = true`) and verify immediate re-read.
    host.settings_store()
        .update(|s| {
            s.final_confirm = true;
        })
        .unwrap();
    assert_eq!(
        evaluate_pre_dispatch(&host, None, &exact, 3_000),
        PreDispatchDecision::Ask(AskReason::PolicyAlwaysAskRulesPaused { paused_count: 1 })
    );

    // Also verify bot runtime_mode ApprovalRequired triggers Always-Ask even after settings reset.
    host.settings_store()
        .update(|s| {
            s.final_confirm = false;
        })
        .unwrap();
    resume_rule(&host, &bot_id, &created.id, 4_000).unwrap();
    let policy = LiveApprovalPolicy {
        always_ask: is_always_ask_mode(&RuntimeMode::ApprovalRequired),
        ..read_live_policy(&host, &bot_id, None)
    };
    assert!(policy.always_ask);
}
