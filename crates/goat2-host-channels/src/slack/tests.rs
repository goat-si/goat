use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{
    BotId, InputSource, RuntimeMode, SLACK_BOT_BINDING_LIMIT, SlackAuthMode, SlackBotBinding,
    SlackChannelScope, SlackConnectionStatus, SlackOutboxStatus,
};
use goat2_control::state::{Command, Lease, Response};
use tempfile::TempDir;

use super::auth::{
    SlackAuthDecision, SlackAuthDenyReason, SlackAuthGuard, SlackAuthRequest, SlackBotBindingError,
    cap_runtime_mode, resolve_bot_binding, validate_bot_bindings,
};
use super::dedup::{DedupMatchKind, DedupOutcome, SLACK_DEDUP_TTL_MS, SlackDedupStore};
use super::lease::{
    InMemoryControlLeaseBackend, LeaseError, SlackLeaseBackend, SlackLeaseCoordinator,
    slack_socket_lease_key,
};
use super::outbox::{OutboxEnqueueRequest, OutboxError, SlackOutboxConfig, SlackOutboxLedger};
use super::{
    SlackChannelError, SlackChannelManager, SlackConfigureRequest, SlackCredentialsUpdate,
    SlackDeliveryResult, SlackInboundEvent, SlackIngestOutcome, SlackLeaseRenewOutcome,
    SlackManagerError, SlackTokenVerifier, VerifiedSlackIdentity, parse_dm_link_code,
    redact_slack_error,
};

use super::tests_support::{
    T0, configure_ready_connection, fake_token, new_test_manager, sample_reply_address,
};

#[test]
fn lease_coordinator_monotonic_fencing_and_failover() {
    let coordinator =
        SlackLeaseCoordinator::with_ttl(Arc::new(InMemoryControlLeaseBackend::new()), 15_000);
    assert_eq!(
        slack_socket_lease_key("slack-abc"),
        "slack.socket/slack-abc"
    );

    let first = coordinator.acquire("slack-abc", "mac-a", T0).unwrap();
    assert_eq!(first.lease_key, "slack.socket/slack-abc");
    assert_eq!(first.holder_machine_id.as_deref(), Some("mac-a"));
    assert!(first.active);
    assert!(first.lease_seq >= 1);

    // Another machine is refused while lease is live.
    let err = coordinator
        .acquire("slack-abc", "mac-b", T0 + 5_000)
        .unwrap_err();
    assert!(matches!(
        err,
        LeaseError::HeldByOther { ref holder, current_fence, .. }
            if holder == "mac-a" && current_fence == first.lease_seq
    ));

    // Renew succeeds for current holder and fence.
    let renewed = coordinator
        .renew("slack-abc", "mac-a", first.lease_seq, T0 + 10_000)
        .unwrap();
    assert_eq!(renewed.lease_seq, first.lease_seq);
    assert_eq!(renewed.expires_at_ms, Some(T0 + 25_000));
    assert!(
        coordinator
            .verify_fence("slack-abc", "mac-a", first.lease_seq, T0 + 20_000)
            .is_ok()
    );

    // Wrong holder fails verification.
    assert!(matches!(
        coordinator.verify_fence("slack-abc", "mac-b", first.lease_seq, T0 + 20_000),
        Err(LeaseError::WrongHolder { .. })
    ));

    // Expired fence fails verification.
    assert!(matches!(
        coordinator.verify_fence("slack-abc", "mac-a", first.lease_seq, T0 + 25_000),
        Err(LeaseError::Expired { .. })
    ));

    // After expiry, mac-b acquires with a strictly higher lease_seq.
    let second = coordinator
        .acquire("slack-abc", "mac-b", T0 + 25_001)
        .unwrap();
    assert!(second.lease_seq > first.lease_seq);
    assert!(
        coordinator
            .verify_fence("slack-abc", "mac-b", second.lease_seq, T0 + 26_000)
            .is_ok()
    );

    // Old holder with stale lease_seq is rejected on both verify and renew.
    assert!(matches!(
        coordinator.verify_fence("slack-abc", "mac-a", first.lease_seq, T0 + 26_000),
        Err(LeaseError::StaleFence { .. })
    ));
    assert!(matches!(
        coordinator.renew("slack-abc", "mac-a", first.lease_seq, T0 + 26_000),
        Err(LeaseError::StaleFence { .. })
    ));

    // Release invalidates second's fence permanently; next acquire is strictly higher again.
    coordinator
        .release("slack-abc", "mac-b", second.lease_seq, T0 + 27_000)
        .unwrap();
    assert!(matches!(
        coordinator.verify_fence("slack-abc", "mac-b", second.lease_seq, T0 + 27_500),
        Err(LeaseError::StaleFence { .. })
    ));
    let third = coordinator
        .acquire("slack-abc", "mac-a", T0 + 28_000)
        .unwrap();
    assert!(third.lease_seq > second.lease_seq);
}

#[test]
fn dedup_store_24h_dual_keys_isolation_and_expiry() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("slack.sqlite");
    let store = SlackDedupStore::open(&db_path).unwrap();

    // First admission records both event_id and client_msg_id.
    assert_eq!(
        store
            .check_and_record("conn-1", Some("Ev001"), Some("cmsg-1"), T0)
            .unwrap(),
        DedupOutcome::Admitted
    );
    assert_eq!(store.active_count(T0).unwrap(), 2);

    // Same event_id -> duplicate.
    assert_eq!(
        store
            .check_and_record("conn-1", Some("Ev001"), Some("cmsg-new"), T0 + 1_000)
            .unwrap(),
        DedupOutcome::Duplicate {
            matched_by: DedupMatchKind::EventId
        }
    );

    // Different event_id, same client_msg_id -> duplicate.
    assert_eq!(
        store
            .check_and_record("conn-1", Some("Ev002"), Some("cmsg-1"), T0 + 2_000)
            .unwrap(),
        DedupOutcome::Duplicate {
            matched_by: DedupMatchKind::ClientMsgId
        }
    );

    // Both matching -> Both.
    assert_eq!(
        store
            .check_and_record("conn-1", Some("Ev001"), Some("cmsg-1"), T0 + 3_000)
            .unwrap(),
        DedupOutcome::Duplicate {
            matched_by: DedupMatchKind::Both
        }
    );

    // Different connection_id does not collide.
    assert_eq!(
        store
            .check_and_record("conn-2", Some("Ev001"), Some("cmsg-1"), T0 + 3_000)
            .unwrap(),
        DedupOutcome::Admitted
    );

    // Reopen from disk to prove durability.
    drop(store);
    let reopened = SlackDedupStore::open(&db_path).unwrap();
    assert_eq!(
        reopened
            .check_and_record(
                "conn-1",
                Some("Ev003"),
                Some("cmsg-1"),
                T0 + SLACK_DEDUP_TTL_MS - 1
            )
            .unwrap(),
        DedupOutcome::Duplicate {
            matched_by: DedupMatchKind::ClientMsgId
        }
    );

    // At exactly 24h TTL, entries are expired and pruned cleanly.
    let expired_at = T0 + SLACK_DEDUP_TTL_MS;
    assert_eq!(reopened.prune_expired(expired_at).unwrap(), 2);
    assert_eq!(
        reopened
            .check_and_record("conn-1", Some("Ev001"), Some("cmsg-1"), expired_at)
            .unwrap(),
        DedupOutcome::Admitted
    );
}

#[test]
fn outbox_ledger_idempotency_backoff_429_dead_letter_fencing_and_redaction() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("outbox.sqlite");
    let ledger = SlackOutboxLedger::open_with_config(
        &db_path,
        SlackOutboxConfig {
            max_attempts: 3,
            base_backoff_ms: 1_000,
            max_backoff_ms: 10_000,
        },
    )
    .unwrap();

    let first = ledger
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "conn-1".into(),
                idempotency_key: "idem-1".into(),
                lease_seq: 2,
                reply_address: sample_reply_address(),
                text: "Hello Slack".into(),
                max_attempts: None,
            },
            T0,
        )
        .unwrap();
    assert!(first.created);
    assert_eq!(first.entry.status, SlackOutboxStatus::Pending);

    // Idempotent duplicate enqueue returns the same entry without creating a second row.
    let dup = ledger
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "conn-1".into(),
                idempotency_key: "idem-1".into(),
                lease_seq: 2,
                reply_address: sample_reply_address(),
                text: "Hello Slack".into(),
                max_attempts: None,
            },
            T0 + 50,
        )
        .unwrap();
    assert!(!dup.created);
    assert_eq!(dup.entry.outbox_id, first.entry.outbox_id);

    // Stale lease_seq=1 is rejected.
    assert!(matches!(
        ledger.claim_due("conn-1", 1, T0 + 100, 10),
        Err(OutboxError::StaleLeaseFence {
            provided: 1,
            highest: 2
        })
    ));

    // Attempt 1 claimed -> fails with retryable error containing tokens -> redacted + exp backoff (1s).
    let claimed = ledger.claim_due("conn-1", 2, T0 + 100, 10).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].attempts, 1);
    assert_eq!(claimed[0].status, SlackOutboxStatus::InFlight);

    let err_with_tokens = format!(
        "HTTP 500 with {} and {}",
        fake_token("xoxb", "111111111111-222222222222-TopSecretBot"),
        fake_token("xapp", "1-A1234567890-999999-AppSecretTok"),
    );
    let after_1 = ledger
        .mark_retryable_failure(
            &claimed[0].outbox_id,
            2,
            &err_with_tokens,
            None,
            &["custom-signing-secret-xyz"],
            T0 + 200,
        )
        .unwrap();
    assert_eq!(after_1.status, SlackOutboxStatus::Pending);
    assert_eq!(after_1.next_attempt_at_ms, T0 + 1_200);
    let err_txt = after_1.last_error.as_deref().unwrap();
    assert!(!err_txt.contains("xoxb-"));
    assert!(!err_txt.contains("xapp-"));
    assert!(!err_txt.contains("TopSecretBot"));
    assert!(!err_txt.contains("AppSecretTok"));
    assert!(err_txt.contains("[REDACTED]"));

    // Not due before T0 + 1_200.
    assert!(
        ledger
            .claim_due("conn-1", 2, T0 + 1_199, 10)
            .unwrap()
            .is_empty()
    );

    // Attempt 2 claimed -> HTTP 429 with explicit Retry-After = 45_000ms strictly respected.
    let claimed2 = ledger.claim_due("conn-1", 2, T0 + 1_200, 10).unwrap();
    assert_eq!(claimed2.len(), 1);
    assert_eq!(claimed2[0].attempts, 2);
    let after_2 = ledger
        .mark_retryable_failure(
            &claimed2[0].outbox_id,
            2,
            "HTTP 429 ratelimited",
            Some(45_000),
            &[],
            T0 + 1_300,
        )
        .unwrap();
    assert_eq!(after_2.status, SlackOutboxStatus::Pending);
    assert_eq!(after_2.next_attempt_at_ms, T0 + 46_300);

    // Not due during Retry-After window.
    assert!(
        ledger
            .claim_due("conn-1", 2, T0 + 46_299, 10)
            .unwrap()
            .is_empty()
    );

    // Attempt 3 claimed -> fails -> reaches max_attempts (3) -> DeadLetter!
    let claimed3 = ledger.claim_due("conn-1", 2, T0 + 46_300, 10).unwrap();
    assert_eq!(claimed3.len(), 1);
    assert_eq!(claimed3[0].attempts, 3);
    let after_3 = ledger
        .mark_retryable_failure(
            &claimed3[0].outbox_id,
            2,
            "still failing",
            None,
            &[],
            T0 + 46_400,
        )
        .unwrap();
    assert_eq!(after_3.status, SlackOutboxStatus::DeadLetter);

    // Enqueue a second item, claim under lease_seq 2, then simulate failover to lease_seq 3.
    let second = ledger
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "conn-1".into(),
                idempotency_key: "idem-2".into(),
                lease_seq: 2,
                reply_address: sample_reply_address(),
                text: "Second reply".into(),
                max_attempts: None,
            },
            T0 + 50_000,
        )
        .unwrap();
    let _in_flight = ledger.claim_due("conn-1", 2, T0 + 50_000, 10).unwrap();

    // New holder with lease_seq 3 cannot know whether holder 2 posted the in-flight row: it
    // becomes ambiguous (S4a: an unknown outcome is never resent).
    assert_eq!(
        ledger
            .mark_stale_in_flight_ambiguous("conn-1", 3, T0 + 51_000)
            .unwrap(),
        1
    );
    // Old holder (lease_seq 2) can no longer mark it delivered.
    assert!(matches!(
        ledger.mark_delivered(&second.entry.outbox_id, 2, "1700.1", T0 + 51_100),
        Err(OutboxError::StaleLeaseFence {
            provided: 2,
            highest: 3
        })
    ));

    // Reopen from disk: the ambiguous row stays ambiguous and is never claimed again.
    drop(ledger);
    let reopened = SlackOutboxLedger::open(&db_path).unwrap();
    assert!(
        reopened
            .claim_due("conn-1", 3, T0 + 51_200, 10)
            .unwrap()
            .is_empty()
    );
    let settled = reopened.get(&second.entry.outbox_id).unwrap().unwrap();
    assert_eq!(settled.status, SlackOutboxStatus::Ambiguous);
}

#[test]
fn auth_guard_linked_default_workspace_ceiling_scope_and_bindings() {
    let guard = SlackAuthGuard::open_in_memory().unwrap();

    // Runtime mode ceiling logic.
    assert_eq!(
        cap_runtime_mode(&RuntimeMode::FullAccess, &RuntimeMode::ApprovalRequired),
        RuntimeMode::ApprovalRequired
    );
    assert_eq!(
        cap_runtime_mode(&RuntimeMode::ApprovalRequired, &RuntimeMode::FullAccess),
        RuntimeMode::ApprovalRequired
    );
    assert_eq!(
        cap_runtime_mode(&RuntimeMode::AutoAcceptEdits, &RuntimeMode::Auto),
        RuntimeMode::AutoAcceptEdits
    );
    assert_eq!(
        cap_runtime_mode(
            &RuntimeMode::Unknown("future".into()),
            &RuntimeMode::FullAccess
        ),
        RuntimeMode::ApprovalRequired
    );

    // Bot binding validation: limit 100 + duplicate channel rejection.
    let too_many: Vec<SlackBotBinding> = (0..=SLACK_BOT_BINDING_LIMIT)
        .map(|i| SlackBotBinding {
            channel_id: format!("C{i:04}"),
            bot_id: BotId::from("bot-1"),
        })
        .collect();
    assert!(matches!(
        validate_bot_bindings(&too_many),
        Err(SlackBotBindingError::LimitExceeded {
            count: 101,
            limit: 100
        })
    ));

    let dup_bindings = vec![
        SlackBotBinding {
            channel_id: "C1".into(),
            bot_id: BotId::from("bot-a"),
        },
        SlackBotBinding {
            channel_id: "C1".into(),
            bot_id: BotId::from("bot-b"),
        },
    ];
    assert!(matches!(
        validate_bot_bindings(&dup_bindings),
        Err(SlackBotBindingError::DuplicateChannel { ref channel_id }) if channel_id == "C1"
    ));

    let case_variant_dup_bindings = vec![
        SlackBotBinding {
            channel_id: "C1".into(),
            bot_id: BotId::from("bot-a"),
        },
        SlackBotBinding {
            channel_id: " c1 ".into(),
            bot_id: BotId::from("bot-b"),
        },
    ];
    assert!(matches!(
        validate_bot_bindings(&case_variant_dup_bindings),
        Err(SlackBotBindingError::DuplicateChannel { ref channel_id }) if channel_id == "C1"
    ));

    let valid_bindings = vec![SlackBotBinding {
        channel_id: "C1".into(),
        bot_id: BotId::from("bot-a"),
    }];
    validate_bot_bindings(&valid_bindings).unwrap();
    assert_eq!(
        resolve_bot_binding(&valid_bindings, "C1"),
        Some(BotId::from("bot-a"))
    );
    assert_eq!(
        resolve_bot_binding(&valid_bindings, "c1"),
        Some(BotId::from("bot-a"))
    );
    let lowercase_binding = vec![SlackBotBinding {
        channel_id: " c1 ".into(),
        bot_id: BotId::from("bot-a"),
    }];
    assert_eq!(
        resolve_bot_binding(&lowercase_binding, "C1"),
        Some(BotId::from("bot-a"))
    );
    let legacy_then_canonical_bindings = vec![
        SlackBotBinding {
            channel_id: "c1".into(),
            bot_id: BotId::from("bot-legacy"),
        },
        SlackBotBinding {
            channel_id: "C1".into(),
            bot_id: BotId::from("bot-canonical"),
        },
    ];
    assert_eq!(
        resolve_bot_binding(&legacy_then_canonical_bindings, "C1"),
        Some(BotId::from("bot-canonical"))
    );
    assert_eq!(resolve_bot_binding(&valid_bindings, "C2"), None);

    // Linked-default config denies unlinked users.
    let mut cfg = goat2_contracts::SlackConnectionConfig {
        tool_opt_ins: Default::default(),
        has_user_token: false,
        connection_id: "conn-1".into(),
        enabled: true,
        has_app_token: true,
        has_bot_token: true,
        has_signing_secret: false,
        team_id: Some("T1".into()),
        bot_user_id: Some("UBOT".into()),
        auth_mode: SlackAuthMode::default(),
        unlinked_runtime_mode_ceiling: RuntimeMode::ApprovalRequired,
        channel_scope: SlackChannelScope::Listed,
        allowed_channel_ids: vec!["C1".into()],
        bot_bindings: valid_bindings,
        status: SlackConnectionStatus::Connected,
        last_error: None,
        last_delivery_error: None,
        lease: None,
        scope_report: None,
    };
    assert_eq!(cfg.auth_mode, SlackAuthMode::Linked);

    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T1",
                    channel_id: "C1",
                    slack_user_id: "U_UNLINKED",
                    is_direct_message: false,
                    requested_runtime_mode: Some(RuntimeMode::FullAccess),
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::AccountNotLinked
        }
    );

    // Channel not in allowlist is denied.
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T1",
                    channel_id: "C_OTHER",
                    slack_user_id: "U_LINKED",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::ChannelNotAllowed {
                channel_id: "C_OTHER".into()
            }
        }
    );

    // Workspace mismatch is denied.
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T_WRONG",
                    channel_id: "C1",
                    slack_user_id: "U_LINKED",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::WorkspaceMismatch {
                expected: "T1".into(),
                actual: "T_WRONG".into(),
            }
        }
    );

    // Link user with FullAccess ceiling -> allowed up to FullAccess & resolved bot_id.
    guard
        .link_user_with_ceiling(
            "conn-1",
            "T1",
            "U_LINKED",
            "acct-jun",
            RuntimeMode::FullAccess,
            T0,
        )
        .unwrap();
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T1",
                    channel_id: "C1",
                    slack_user_id: "U_LINKED",
                    is_direct_message: false,
                    requested_runtime_mode: Some(RuntimeMode::FullAccess),
                },
            )
            .unwrap(),
        SlackAuthDecision::Allowed {
            goat_account_id: Some("acct-jun".into()),
            linked: true,
            effective_runtime_mode: RuntimeMode::FullAccess,
            bound_bot_id: Some(BotId::from("bot-a")),
        }
    );

    // Switching to Workspace mode permits unlinked users ONLY up to ceiling.
    cfg.auth_mode = SlackAuthMode::Workspace;
    cfg.unlinked_runtime_mode_ceiling = RuntimeMode::AutoAcceptEdits;
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T1",
                    channel_id: "C1",
                    slack_user_id: "U_UNLINKED",
                    is_direct_message: false,
                    requested_runtime_mode: Some(RuntimeMode::FullAccess),
                },
            )
            .unwrap(),
        SlackAuthDecision::Allowed {
            goat_account_id: None,
            linked: false,
            effective_runtime_mode: RuntimeMode::AutoAcceptEdits,
            bound_bot_id: Some(BotId::from("bot-a")),
        }
    );
    // Linked user in Workspace mode still gets full requested mode.
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T1",
                    channel_id: "C1",
                    slack_user_id: "U_LINKED",
                    is_direct_message: false,
                    requested_runtime_mode: Some(RuntimeMode::FullAccess),
                },
            )
            .unwrap(),
        SlackAuthDecision::Allowed {
            goat_account_id: Some("acct-jun".into()),
            linked: true,
            effective_runtime_mode: RuntimeMode::FullAccess,
            bound_bot_id: Some(BotId::from("bot-a")),
        }
    );
}

#[test]
fn manager_lifecycle_ingest_outbox_and_secret_redaction() {
    let (_dir, mgr) = new_test_manager();

    // Missing credentials fails start cleanly.
    mgr.configure_connection(
        SlackConfigureRequest {
            tool_opt_ins: None,
            connection_id: "slack-nocreds".into(),
            enabled: true,
            credentials: None,
            team_id: Some("T01234567".into()),
            bot_user_id: None,
            auth_mode: None,
            unlinked_runtime_mode_ceiling: None,
            channel_scope: None,
            allowed_channel_ids: None,
            bot_bindings: None,
        },
        T0,
    )
    .unwrap();
    assert!(matches!(
        mgr.start_connection("slack-nocreds", "mac-1", T0),
        Err(SlackManagerError::MissingCredentials { .. })
    ));

    // Configure full connection (default auth_mode must be Linked).
    configure_ready_connection(&mgr, "slack-main", None);
    let cfg = mgr.get_connection("slack-main", T0).unwrap().unwrap();
    assert_eq!(cfg.auth_mode, SlackAuthMode::Linked);
    assert!(cfg.has_app_token);
    assert!(cfg.has_bot_token);
    assert!(cfg.has_signing_secret);

    // Start acquires lease and sets Connected.
    let started = mgr.start_connection("slack-main", "mac-1", T0).unwrap();
    assert_eq!(started.status, SlackConnectionStatus::Connected);
    let lease1 = started.lease.as_ref().expect("lease present");
    assert!(lease1.active);
    let seq1 = lease1.lease_seq;

    let ping = mgr.test_ping("slack-main", T0 + 100).unwrap();
    assert!(ping.ready);
    assert_eq!(ping.lease_seq, Some(seq1));
    assert!(!ping.message.contains("xoxb-"));
    assert!(!ping.message.contains("xapp-"));

    // Record error redacts stored tokens and signing secret.
    let raw_socket_err = format!(
        "socket error app={} bot={} sig=signsec-super-secret-value-987654321",
        fake_token("xapp", "1-A0123456789-9999999999999-abcdef1234567890"),
        fake_token("xoxb", "123456789012-1234567890123-SecretBotTokenVal"),
    );
    let redacted = mgr.record_error("slack-main", &raw_socket_err).unwrap();
    assert!(!redacted.contains("SecretBotTokenVal"));
    assert!(!redacted.contains("abcdef1234567890"));
    assert!(!redacted.contains("signsec-super-secret-value-987654321"));

    // Reconnect bumps lease_seq strictly monotonically and clears transient error.
    let reconnected = mgr
        .reconnect_connection("slack-main", "mac-1", T0 + 500)
        .unwrap();
    assert_eq!(reconnected.status, SlackConnectionStatus::Connected);
    assert!(reconnected.last_error.is_none());
    let seq2 = reconnected.lease.as_ref().unwrap().lease_seq;
    assert!(seq2 > seq1);

    // Renew with old seq1 reports Lost + shutdown_sidecar = true.
    let lost = mgr
        .renew_lease("slack-main", "mac-1", seq1, T0 + 600)
        .unwrap();
    assert!(matches!(
        lost,
        SlackLeaseRenewOutcome::Lost {
            shutdown_sidecar: true,
            ..
        }
    ));

    // Renew with current seq2 restores Connected.
    let renewed = mgr
        .renew_lease("slack-main", "mac-1", seq2, T0 + 700)
        .unwrap();
    assert!(matches!(renewed, SlackLeaseRenewOutcome::Renewed(ref s) if s.lease_seq == seq2));

    // Inbound event with stale lease_seq (seq1) is rejected BEFORE touching dedup!
    let base_event = SlackInboundEvent {
        connection_id: "slack-main".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq1,
        event_id: Some("Ev100".into()),
        client_msg_id: Some("cm-100".into()),
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "C01234567".into(),
        channel_name: None,
        is_direct_message: false,
        user_id: "U_ALICE".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: Some("1700000000.000100".into()),
        message_ts: "1700000001.000200".into(),
        reply_broadcast: false,
        text: "deploy staging".into(),
        requested_runtime_mode: Some(RuntimeMode::FullAccess),
    };
    assert!(matches!(
        mgr.ingest_event(base_event.clone(), T0 + 800).unwrap(),
        SlackIngestOutcome::RejectedStaleLease { .. }
    ));

    // Same event with valid seq2 is NOT treated as duplicate (stale holder did not poison dedup),
    // but IS denied because U_ALICE is not linked yet under Linked-default mode.
    let valid_event = SlackInboundEvent {
        lease_seq: seq2,
        ..base_event.clone()
    };
    assert_eq!(
        mgr.ingest_event(valid_event, T0 + 900).unwrap(),
        SlackIngestOutcome::Denied {
            reason: SlackAuthDenyReason::AccountNotLinked
        }
    );

    // Link U_ALICE with FullAccess ceiling and send a fresh event -> accepted with InputSource::Slack and bound bot.
    mgr.auth()
        .link_user_with_ceiling(
            "slack-main",
            "T01234567",
            "U_ALICE",
            "acct-alice",
            RuntimeMode::FullAccess,
            T0 + 950,
        )
        .unwrap();
    let linked_event = SlackInboundEvent {
        lease_seq: seq2,
        event_id: Some("Ev101".into()),
        client_msg_id: Some("cm-101".into()),
        ..base_event
    };
    let accepted = match mgr.ingest_event(linked_event.clone(), T0 + 1_000).unwrap() {
        SlackIngestOutcome::Accepted(a) => *a,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert!(accepted.linked);
    assert_eq!(accepted.goat_account_id.as_deref(), Some("acct-alice"));
    assert_eq!(accepted.bound_bot_id, Some(BotId::from("bot-ops")));
    assert_eq!(accepted.effective_runtime_mode, RuntimeMode::FullAccess);
    assert!(accepted.input_source.is_human());
    assert!(matches!(
        accepted.input_source,
        InputSource::Slack {
            ref connection_id,
            ref channel_id,
            ref user_id,
            ..
        } if connection_id == "slack-main" && channel_id == "C01234567" && user_id == "U_ALICE"
    ));

    // Redelivery with new event_id and new message_ts but same client_msg_id is dropped by ClientMsgId.
    let retry_event = SlackInboundEvent {
        event_id: Some("Ev102".into()),
        message_ts: "1700000001.000299".into(),
        ..linked_event
    };
    assert_eq!(
        mgr.ingest_event(retry_event, T0 + 1_100).unwrap(),
        SlackIngestOutcome::Duplicate {
            matched_by: DedupMatchKind::ClientMsgId
        }
    );

    // Enqueue and flush outbox replies: 429 retry then delivered.
    let enq = mgr
        .enqueue_reply(
            "slack-main",
            "mac-1",
            seq2,
            "reply-1",
            sample_reply_address(),
            "Staging deployed!",
            T0 + 1_200,
        )
        .unwrap();
    assert!(enq[0].created);

    let first_flush = mgr
        .flush_outbox("slack-main", "mac-1", seq2, T0 + 1_250, 10, |_| {
            SlackDeliveryResult::RetryableError {
                message: format!(
                    "429 using {}",
                    fake_token("xoxb", "123456789012-1234567890123-SecretBotTokenVal")
                ),
                retry_after_ms: Some(5_000),
            }
        })
        .unwrap();
    assert_eq!(first_flush.len(), 1);
    assert_eq!(first_flush[0].status, SlackOutboxStatus::Pending);
    assert_eq!(first_flush[0].next_attempt_at_ms, T0 + 6_250);
    assert!(
        !first_flush[0]
            .last_error
            .as_deref()
            .unwrap()
            .contains("SecretBotTokenVal")
    );

    // Renew lease before retry window completes, then flush at T0 + 6_250.
    let second_flush = mgr
        .flush_outbox("slack-main", "mac-1", seq2, T0 + 6_250, 10, |_| {
            SlackDeliveryResult::Delivered {
                slack_message_ts: "1700000006.000500".into(),
            }
        })
        .unwrap();
    assert_eq!(second_flush.len(), 1);
    assert_eq!(second_flush[0].status, SlackOutboxStatus::Delivered);
    assert_eq!(
        second_flush[0].slack_message_ts.as_deref(),
        Some("1700000006.000500")
    );

    // Stop releases lease and disables connection.
    let stopped = mgr
        .stop_connection("slack-main", "mac-1", T0 + 7_000)
        .unwrap();
    assert_eq!(stopped.status, SlackConnectionStatus::Disabled);
    assert!(!stopped.lease.as_ref().unwrap().active);
}

#[test]
fn redact_slack_error_scrubs_all_slack_token_forms() {
    let raw = format!(
        "failed auth: {} {} {} secret=my_signing_secret",
        fake_token("xoxb", "123456-789012-abcdef123456"),
        fake_token("xapp", "1-A0123456-987654-zyxwvu987654"),
        fake_token("xoxp", "111111-222222-333333-abcdef"),
    );
    let cleaned = redact_slack_error(&raw, &["my_signing_secret"]);
    assert!(!cleaned.contains("xoxb-"));
    assert!(!cleaned.contains("xapp-"));
    assert!(!cleaned.contains("xoxp-"));
    assert!(!cleaned.contains("my_signing_secret"));
}

// --- P1-1: DMs under `listed` channel scope ---

#[test]
fn listed_channel_scope_admits_explicit_dm_and_denies_unlisted_channels() {
    let guard = SlackAuthGuard::open_in_memory().unwrap();
    guard
        .link_user("conn-dm", "T123", "U_JUN", "acct-jun", T0)
        .unwrap();

    let cfg = goat2_contracts::SlackConnectionConfig {
        tool_opt_ins: Default::default(),
        has_user_token: false,
        connection_id: "conn-dm".into(),
        enabled: true,
        has_app_token: true,
        has_bot_token: true,
        has_signing_secret: false,
        team_id: Some("T123".into()),
        bot_user_id: Some("UBOT".into()),
        auth_mode: SlackAuthMode::Linked,
        unlinked_runtime_mode_ceiling: RuntimeMode::ApprovalRequired,
        channel_scope: SlackChannelScope::Listed,
        allowed_channel_ids: vec!["C111".into()],
        bot_bindings: Vec::new(),
        status: SlackConnectionStatus::Connected,
        last_error: None,
        last_delivery_error: None,
        lease: None,
        scope_report: None,
    };

    // Explicit DM (`is_direct_message: true`) is admitted even though D0123456789 is not in allowed_channel_ids.
    assert!(matches!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T123",
                    channel_id: "D0123456789",
                    slack_user_id: "U_JUN",
                    is_direct_message: true,
                    requested_runtime_mode: Some(RuntimeMode::Auto),
                },
            )
            .unwrap(),
        SlackAuthDecision::Allowed {
            linked: true,
            ref goat_account_id,
            ..
        } if goat_account_id.as_deref() == Some("acct-jun")
    ));

    // Unlisted channel C999 (`is_direct_message: false`) is denied.
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T123",
                    channel_id: "C999",
                    slack_user_id: "U_JUN",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::ChannelNotAllowed {
                channel_id: "C999".into()
            }
        }
    );

    // A lowercase persisted allowlist entry still matches Slack's canonical uppercase event ID.
    let mut lowercase_allowed_cfg = cfg.clone();
    lowercase_allowed_cfg.allowed_channel_ids = vec![" c111 ".into()];
    assert!(matches!(
        guard
            .authorize(
                &lowercase_allowed_cfg,
                &SlackAuthRequest {
                    team_id: "T123",
                    channel_id: "C111",
                    slack_user_id: "U_JUN",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Allowed { linked: true, .. }
    ));

    // Do NOT infer DM from leading `D` prefix alone when `is_direct_message: false`.
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T123",
                    channel_id: "D0123456789",
                    slack_user_id: "U_JUN",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::ChannelNotAllowed {
                channel_id: "D0123456789".into()
            }
        }
    );
}

// --- P1-2a: Restart fence continuity across reopen ---

#[test]
fn update_routing_canonicalizes_slack_channel_ids_and_persists_across_reopen() {
    let dir = TempDir::new().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");
    let backend = Arc::new(InMemoryControlLeaseBackend::new());
    let mgr1 = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend.clone()).unwrap();
    configure_ready_connection(&mgr1, "slack-routing-case", None);

    let updated = mgr1
        .update_routing(
            "slack-routing-case",
            None,
            None,
            None,
            Some(SlackChannelScope::Listed),
            Some(vec![" c2222222222 ".into(), "C2222222222".into()]),
            Some(vec![SlackBotBinding {
                channel_id: " c2222222222 ".into(),
                bot_id: BotId::from("bot-a"),
            }]),
            T0,
        )
        .unwrap();
    assert_eq!(updated.allowed_channel_ids, vec!["C2222222222"]);
    assert_eq!(updated.bot_bindings[0].channel_id, "C2222222222");
    drop(mgr1);

    let mgr2 = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend).unwrap();
    let reopened = mgr2
        .get_connection("slack-routing-case", T0 + 1)
        .unwrap()
        .unwrap();
    assert_eq!(reopened.allowed_channel_ids, vec!["C2222222222"]);
    assert_eq!(reopened.bot_bindings[0].channel_id, "C2222222222");
}

#[test]
fn load_canonicalizes_legacy_slack_routing_rows_and_surfaces_conflicts() {
    let dir = TempDir::new().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");
    let backend = Arc::new(InMemoryControlLeaseBackend::new());
    let mgr1 = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend.clone()).unwrap();
    configure_ready_connection(&mgr1, "slack-legacy-routing", None);
    drop(mgr1);

    let conn = rusqlite::Connection::open(state_dir.join("state.sqlite")).unwrap();
    conn.execute(
        "UPDATE slack_connections
         SET allowed_channel_ids_json = ?2, bot_bindings_json = ?3
         WHERE connection_id = ?1",
        rusqlite::params![
            "slack-legacy-routing",
            serde_json::to_string(&vec![" c2222222222 ", "C2222222222", "c3333333333"]).unwrap(),
            serde_json::to_string(&vec![
                serde_json::json!({"channelId":" c2222222222 ","botId":"bot-a"}),
                serde_json::json!({"channelId":"C2222222222","botId":"bot-a"}),
                serde_json::json!({"channelId":"c2222222222","botId":"bot-b"}),
            ])
            .unwrap(),
        ],
    )
    .unwrap();
    drop(conn);

    let mgr2 = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend).unwrap();
    let reopened = mgr2
        .get_connection("slack-legacy-routing", T0 + 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        reopened.allowed_channel_ids,
        vec!["C2222222222", "C3333333333"]
    );
    assert_eq!(reopened.bot_bindings.len(), 2);
    assert!(
        reopened
            .bot_bindings
            .iter()
            .all(|binding| binding.channel_id == "C2222222222")
    );
    assert_eq!(
        reopened
            .bot_bindings
            .iter()
            .map(|binding| binding.bot_id.as_str())
            .collect::<Vec<_>>(),
        vec!["bot-a", "bot-b"]
    );
    let last_error = reopened.last_error.unwrap_or_default();
    assert!(last_error.contains("Conflicting Slack bot routing"));
    assert!(last_error.contains("C2222222222"));
}

#[test]
fn reopen_seeds_lease_backend_above_persisted_outbox_fence() {
    let dir = TempDir::new().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");

    let mgr1 = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    configure_ready_connection(&mgr1, "slack-restart", None);

    let started1 = mgr1.start_connection("slack-restart", "mac-1", T0).unwrap();
    let seq1 = started1.lease.as_ref().unwrap().lease_seq;
    assert_eq!(seq1, 1);

    // Reconnect releases (index 2) and reacquires (index 3).
    let reconnected = mgr1
        .reconnect_connection("slack-restart", "mac-1", T0 + 100)
        .unwrap();
    let seq_before_restart = reconnected.lease.as_ref().unwrap().lease_seq;
    assert_eq!(seq_before_restart, 3);
    assert_eq!(mgr1.outbox().max_observed_fence().unwrap(), 3);
    drop(mgr1);

    // Simulate host restart with a brand-new InMemoryControlLeaseBackend starting from 1.
    let mgr2 = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    let started2 = mgr2
        .start_connection("slack-restart", "mac-1", T0 + 1_000)
        .unwrap();
    let seq_after_restart = started2.lease.as_ref().unwrap().lease_seq;
    assert!(
        seq_after_restart >= 4,
        "expected fence >= 4 after restart, got {seq_after_restart}"
    );
    assert_eq!(started2.status, SlackConnectionStatus::Connected);

    // Outbox enqueue succeeds under the new higher fence.
    let enq = mgr2
        .enqueue_reply(
            "slack-restart",
            "mac-1",
            seq_after_restart,
            "post-restart-reply",
            sample_reply_address(),
            "Back online!",
            T0 + 1_100,
        )
        .unwrap();
    assert!(enq[0].created);
    assert_eq!(enq[0].entry.lease_seq, seq_after_restart);
}

// --- P1-2b: Rollback on post-acquire fence advance failure ---

struct NonSeededLowFenceBackend {
    inner: InMemoryControlLeaseBackend,
}

impl SlackLeaseBackend for NonSeededLowFenceBackend {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, LeaseError> {
        self.inner.apply_command(now_ms, cmd)
    }

    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError> {
        self.inner.current_lease(key)
    }

    fn clock_ms(&self) -> Result<u64, LeaseError> {
        self.inner.clock_ms()
    }

    // Intentionally ignore seed_min_fence so the backend returns a stale low fence (1)
    // against an outbox that already recorded a higher fence (50).
    fn seed_min_fence(&self, _min_fence: u64) {}
}

#[test]
fn start_and_reconnect_roll_back_lease_and_set_error_on_post_acquire_failure() {
    let dir = TempDir::new().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");

    let backend = Arc::new(NonSeededLowFenceBackend {
        inner: InMemoryControlLeaseBackend::starting_at(1),
    });
    let mgr = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend).unwrap();
    configure_ready_connection(&mgr, "slack-rollback", None);

    // Pre-advance outbox fence to 50 so acquire(fence=1) fails advance_lease_fence.
    mgr.outbox()
        .advance_lease_fence("slack-rollback", 50)
        .unwrap();

    let err = mgr
        .start_connection("slack-rollback", "mac-1", T0)
        .unwrap_err();
    assert!(matches!(
        err,
        SlackManagerError::Outbox(OutboxError::StaleLeaseFence {
            provided: 1,
            highest: 50
        })
    ));

    let after_start = mgr.get_connection("slack-rollback", T0).unwrap().unwrap();
    assert_eq!(after_start.status, SlackConnectionStatus::Error);
    assert!(after_start.last_error.is_some());
    assert!(
        !after_start.lease.as_ref().is_some_and(|l| l.active),
        "lease must be released on post-acquire rollback"
    );

    // Same rollback guarantee applies to reconnect_connection.
    let err2 = mgr
        .reconnect_connection("slack-rollback", "mac-1", T0 + 100)
        .unwrap_err();
    assert!(matches!(
        err2,
        SlackManagerError::Outbox(OutboxError::StaleLeaseFence { highest: 50, .. })
    ));
    let after_reconnect = mgr
        .get_connection("slack-rollback", T0 + 100)
        .unwrap()
        .unwrap();
    assert_eq!(after_reconnect.status, SlackConnectionStatus::Error);
    assert!(!after_reconnect.lease.as_ref().is_some_and(|l| l.active));
}

// --- P2-1: Person-only desktop grant separation regression test ---

#[test]
fn input_source_slack_is_human_but_never_matches_local_user_grant() {
    let slack_src = InputSource::Slack {
        connection_id: "slack-main".into(),
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "C01234567".into(),
        channel_name: None,
        user_id: "U_ALICE".into(),
        user_name: None,
        is_direct_message: Some(false),
        thread_ts: Some("1700000000.000100".into()),
        message_ts: "1700000001.000200".into(),
        reply_address: sample_reply_address(),
    };
    assert!(slack_src.is_human());
    assert_ne!(slack_src, InputSource::User);
    assert!(!matches!(slack_src, InputSource::User));
}

// --- P2-4: Host dedup on team:channel:ts ---

#[test]
fn ingest_event_deduplicates_on_team_channel_message_ts_without_client_msg_id() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-dedup-ts", None);
    let started = mgr.start_connection("slack-dedup-ts", "mac-1", T0).unwrap();
    let seq = started.lease.as_ref().unwrap().lease_seq;
    mgr.auth()
        .link_user("slack-dedup-ts", "T01234567", "U_ALICE", "acct-alice", T0)
        .unwrap();

    let first = SlackInboundEvent {
        connection_id: "slack-dedup-ts".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_APP_MENTION_1".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "C01234567".into(),
        channel_name: None,
        is_direct_message: false,
        user_id: "U_ALICE".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000100.000500".into(),
        reply_broadcast: false,
        text: "status check".into(),
        requested_runtime_mode: None,
    };
    assert!(matches!(
        mgr.ingest_event(first.clone(), T0 + 100).unwrap(),
        SlackIngestOutcome::Accepted(_)
    ));

    // Different event_id, client_msg_id: None, same (team_id, channel_id, message_ts) -> duplicate!
    let duplicate_same_ts = SlackInboundEvent {
        event_id: Some("Ev_MESSAGE_2".into()),
        ..first
    };
    assert_eq!(
        mgr.ingest_event(duplicate_same_ts, T0 + 200).unwrap(),
        SlackIngestOutcome::Duplicate {
            matched_by: DedupMatchKind::MessageKey
        }
    );
}

// --- P2-5: Denied events must NOT poison dedup ---

#[test]
fn denied_event_does_not_poison_dedup_after_user_is_linked() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-auth-order", None);
    let started = mgr
        .start_connection("slack-auth-order", "mac-1", T0)
        .unwrap();
    let seq = started.lease.as_ref().unwrap().lease_seq;

    let event = SlackInboundEvent {
        connection_id: "slack-auth-order".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_REDELIVER_1".into()),
        client_msg_id: Some("cmsg-redeliver-1".into()),
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "C01234567".into(),
        channel_name: None,
        is_direct_message: false,
        user_id: "U_NEW".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000200.000100".into(),
        reply_broadcast: false,
        text: "hello after linking".into(),
        requested_runtime_mode: None,
    };

    // Denied while unlinked.
    assert_eq!(
        mgr.ingest_event(event.clone(), T0 + 100).unwrap(),
        SlackIngestOutcome::Denied {
            reason: SlackAuthDenyReason::AccountNotLinked
        }
    );
    assert_eq!(mgr.dedup().active_count(T0 + 100).unwrap(), 0);

    // Link user -> redelivery with the EXACT SAME event_id/client_msg_id/message_ts is admitted!
    mgr.auth()
        .link_user(
            "slack-auth-order",
            "T01234567",
            "U_NEW",
            "acct-new",
            T0 + 150,
        )
        .unwrap();
    assert!(matches!(
        mgr.ingest_event(event.clone(), T0 + 200).unwrap(),
        SlackIngestOutcome::Accepted(_)
    ));

    // Subsequent redelivery AFTER admission is dropped as duplicate.
    assert_eq!(
        mgr.ingest_event(event, T0 + 250).unwrap(),
        SlackIngestOutcome::Duplicate {
            matched_by: DedupMatchKind::Multiple
        }
    );
}

// --- P2-6: Require verified team_id + pluggable SlackTokenVerifier ---

struct StubTokenVerifier {
    mode: StubVerifierMode,
}

enum StubVerifierMode {
    Valid {
        team_id: String,
        bot_user_id: String,
    },
    RejectWithRawToken,
}

impl SlackTokenVerifier for StubTokenVerifier {
    fn verify(
        &self,
        app_token: &str,
        bot_token: &str,
    ) -> Result<VerifiedSlackIdentity, SlackChannelError> {
        match &self.mode {
            StubVerifierMode::Valid {
                team_id,
                bot_user_id,
            } => Ok(VerifiedSlackIdentity {
                team_id: team_id.clone(),
                bot_user_id: bot_user_id.clone(),
                team_name: Some("Acme Workspace".into()),
            }),
            StubVerifierMode::RejectWithRawToken => Err(SlackChannelError::InvalidToken(format!(
                "invalid_auth for app={app_token} bot={bot_token}"
            ))),
        }
    }
}

#[test]
fn auth_guard_fails_closed_when_workspace_unverified_or_empty() {
    let guard = SlackAuthGuard::open_in_memory().unwrap();
    guard
        .link_user("conn-unverified", "T123", "U1", "acct-1", T0)
        .unwrap();

    let mut cfg = goat2_contracts::SlackConnectionConfig {
        tool_opt_ins: Default::default(),
        has_user_token: false,
        connection_id: "conn-unverified".into(),
        enabled: true,
        has_app_token: true,
        has_bot_token: true,
        has_signing_secret: false,
        team_id: None,
        bot_user_id: None,
        auth_mode: SlackAuthMode::Workspace,
        unlinked_runtime_mode_ceiling: RuntimeMode::ApprovalRequired,
        channel_scope: SlackChannelScope::All,
        allowed_channel_ids: Vec::new(),
        bot_bindings: Vec::new(),
        status: SlackConnectionStatus::Connected,
        last_error: None,
        last_delivery_error: None,
        lease: None,
        scope_report: None,
    };

    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T123",
                    channel_id: "C1",
                    slack_user_id: "U1",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::WorkspaceNotVerified
        }
    );

    cfg.team_id = Some("   ".into());
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "T123",
                    channel_id: "C1",
                    slack_user_id: "U1",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::WorkspaceNotVerified
        }
    );

    // Verified team_id denies empty req.team_id.
    cfg.team_id = Some("T123".into());
    assert_eq!(
        guard
            .authorize(
                &cfg,
                &SlackAuthRequest {
                    team_id: "",
                    channel_id: "C1",
                    slack_user_id: "U1",
                    is_direct_message: false,
                    requested_runtime_mode: None,
                },
            )
            .unwrap(),
        SlackAuthDecision::Denied {
            reason: SlackAuthDenyReason::WorkspaceMismatch {
                expected: "T123".into(),
                actual: String::new(),
            }
        }
    );
}

#[test]
fn token_verifier_populates_identity_rejects_mismatch_and_redacts_invalid_tokens() {
    let dir = TempDir::new().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");

    // Valid verifier populates team_id and bot_user_id automatically on configure_connection.
    let valid_mgr = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap()
    .with_token_verifier(Arc::new(StubTokenVerifier {
        mode: StubVerifierMode::Valid {
            team_id: "T_VERIFIED".into(),
            bot_user_id: "U_BOT_VERIFIED".into(),
        },
    }));

    let configured = valid_mgr
        .configure_connection(
            SlackConfigureRequest {
                tool_opt_ins: None,
                connection_id: "slack-verify".into(),
                enabled: true,
                credentials: Some(SlackCredentialsUpdate {
                    user_token: None,
                    clear_user_token: false,
                    app_token: Some(fake_token("xapp", "1-A999-1111-validapptoken123")),
                    bot_token: Some(fake_token("xoxb", "1111-2222-validbottoken456")),
                    signing_secret: None,
                    clear_credentials: false,
                }),
                team_id: None,
                bot_user_id: None,
                auth_mode: None,
                unlinked_runtime_mode_ceiling: None,
                channel_scope: None,
                allowed_channel_ids: None,
                bot_bindings: None,
            },
            T0,
        )
        .unwrap();
    assert_eq!(configured.team_id.as_deref(), Some("T_VERIFIED"));
    assert_eq!(configured.bot_user_id.as_deref(), Some("U_BOT_VERIFIED"));

    // Mismatched explicit team_id is rejected.
    let mismatch = valid_mgr
        .configure_connection(
            SlackConfigureRequest {
                tool_opt_ins: None,
                connection_id: "slack-verify".into(),
                enabled: true,
                credentials: None,
                team_id: Some("T_EXPECTED_OTHER".into()),
                bot_user_id: None,
                auth_mode: None,
                unlinked_runtime_mode_ceiling: None,
                channel_scope: None,
                allowed_channel_ids: None,
                bot_bindings: None,
            },
            T0 + 10,
        )
        .unwrap_err();
    assert!(matches!(
        mismatch,
        SlackManagerError::WorkspaceMismatch {
            ref expected,
            ref actual
        } if expected == "T_EXPECTED_OTHER" && actual == "T_VERIFIED"
    ));

    // test_ping succeeds with valid verifier.
    valid_mgr
        .start_connection("slack-verify", "mac-1", T0 + 20)
        .unwrap();
    let ping = valid_mgr.test_ping("slack-verify", T0 + 30).unwrap();
    assert!(ping.ready);
    drop(valid_mgr);

    // Failing verifier rejects with redacted InvalidToken on both configure_connection and test_ping.
    let bad_mgr = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap()
    .with_token_verifier(Arc::new(StubTokenVerifier {
        mode: StubVerifierMode::RejectWithRawToken,
    }));

    let bad_cfg_err = bad_mgr
        .configure_connection(
            SlackConfigureRequest {
                tool_opt_ins: None,
                connection_id: "slack-bad".into(),
                enabled: true,
                credentials: Some(SlackCredentialsUpdate {
                    user_token: None,
                    clear_user_token: false,
                    app_token: Some(fake_token("xapp", "1-A888-2222-SuperSecretAppTok")),
                    bot_token: Some(fake_token("xoxb", "3333-4444-SuperSecretBotTok")),
                    signing_secret: None,
                    clear_credentials: false,
                }),
                team_id: None,
                bot_user_id: None,
                auth_mode: None,
                unlinked_runtime_mode_ceiling: None,
                channel_scope: None,
                allowed_channel_ids: None,
                bot_bindings: None,
            },
            T0 + 40,
        )
        .unwrap_err();
    match bad_cfg_err {
        SlackManagerError::InvalidToken(msg) => {
            assert!(!msg.contains("SuperSecretAppTok"));
            assert!(!msg.contains("SuperSecretBotTok"));
            assert!(!msg.contains("xapp-"));
            assert!(!msg.contains("xoxb-"));
            assert!(msg.contains("[REDACTED]"));
        }
        other => panic!("expected InvalidToken, got {other:?}"),
    }

    let ping_err = bad_mgr.test_ping("slack-verify", T0 + 50).unwrap_err();
    match ping_err {
        SlackManagerError::InvalidToken(msg) => {
            assert!(!msg.contains("validapptoken123"));
            assert!(!msg.contains("validbottoken456"));
            assert!(msg.contains("[REDACTED]"));
        }
        other => panic!("expected InvalidToken from test_ping, got {other:?}"),
    }
    let after_bad_ping = bad_mgr
        .get_connection("slack-verify", T0 + 50)
        .unwrap()
        .unwrap();
    assert_eq!(after_bad_ping.status, SlackConnectionStatus::Error);
    let stored_err = after_bad_ping.last_error.as_deref().unwrap();
    assert!(!stored_err.contains("validapptoken123"));
    assert!(!stored_err.contains("validbottoken456"));
}

// --- P2-7: Durable connection config persistence in SQLite ---

#[test]
fn connection_config_persists_across_reopen_with_live_secret_flags() {
    let dir = TempDir::new().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");

    let mgr1 = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    mgr1.configure_connection(
        SlackConfigureRequest {
            tool_opt_ins: None,
            connection_id: "slack-persist".into(),
            enabled: true,
            credentials: Some(SlackCredentialsUpdate {
                user_token: None,
                clear_user_token: false,
                app_token: Some(fake_token("xapp", "1-A123-999-persistapp0001")),
                bot_token: Some(fake_token("xoxb", "123-456-persistbot0002")),
                signing_secret: Some("signing-persist-0003".into()),
                clear_credentials: false,
            }),
            team_id: Some("T_PERSIST".into()),
            bot_user_id: Some("U_BOT_P".into()),
            auth_mode: Some(SlackAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::AutoAcceptEdits),
            channel_scope: Some(SlackChannelScope::Listed),
            allowed_channel_ids: Some(vec!["C100".into(), "C200".into()]),
            bot_bindings: Some(vec![SlackBotBinding {
                channel_id: "C100".into(),
                bot_id: BotId::from("bot-release"),
            }]),
        },
        T0,
    )
    .unwrap();
    mgr1.configure_connection(
        SlackConfigureRequest {
            tool_opt_ins: None,
            connection_id: "slack-disabled".into(),
            enabled: false,
            credentials: None,
            team_id: Some("T_OFF".into()),
            bot_user_id: None,
            auth_mode: None,
            unlinked_runtime_mode_ceiling: None,
            channel_scope: None,
            allowed_channel_ids: None,
            bot_bindings: None,
        },
        T0,
    )
    .unwrap();
    drop(mgr1);

    let mgr2 = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    let restored = mgr2
        .get_connection("slack-persist", T0 + 1_000)
        .unwrap()
        .expect("connection persisted across restart");
    assert!(restored.enabled);
    assert_eq!(restored.status, SlackConnectionStatus::Reconnecting);
    assert_eq!(restored.team_id.as_deref(), Some("T_PERSIST"));
    assert_eq!(restored.bot_user_id.as_deref(), Some("U_BOT_P"));
    assert_eq!(restored.auth_mode, SlackAuthMode::Workspace);
    assert_eq!(
        restored.unlinked_runtime_mode_ceiling,
        RuntimeMode::AutoAcceptEdits
    );
    assert_eq!(restored.channel_scope, SlackChannelScope::Listed);
    assert_eq!(restored.allowed_channel_ids, vec!["C100", "C200"]);
    assert_eq!(restored.bot_bindings.len(), 1);
    assert_eq!(restored.bot_bindings[0].bot_id, BotId::from("bot-release"));
    assert!(restored.has_app_token);
    assert!(restored.has_bot_token);
    assert!(restored.has_signing_secret);

    let disabled = mgr2
        .get_connection("slack-disabled", T0 + 1_000)
        .unwrap()
        .expect("disabled connection persisted");
    assert!(!disabled.enabled);
    assert_eq!(disabled.status, SlackConnectionStatus::Disabled);
    assert!(!disabled.has_app_token);
    assert!(!disabled.has_bot_token);
}

#[test]
fn managed_transport_status_transitions_only_enabled_managed_rows() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let secrets_dir = dir.path().join("secrets");
    let mgr = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();

    // 1. Managed OAuth row (no app_token) enabled -> reloads as Reconnecting after restart.
    mgr.upsert_oauth_connection("slack-managed", "T_MANAGED", Some("U_BOT_M"), None, T0)
        .unwrap();
    // 2. Disabled managed row.
    mgr.upsert_oauth_connection("slack-managed-disabled", "T_DIS", Some("U_BOT_D"), None, T0)
        .unwrap();
    mgr.update_routing(
        "slack-managed-disabled",
        Some(false),
        None,
        None,
        None,
        None,
        None,
        T0 + 1,
    )
    .unwrap();
    // 3. Managed row with explicit Error.
    mgr.upsert_oauth_connection("slack-managed-err", "T_ERR", Some("U_BOT_E"), None, T0)
        .unwrap();
    // 4. BYOB Socket Mode row (has app_token).
    configure_ready_connection(&mgr, "slack-byob", None);

    // Simulate host restart.
    drop(mgr);
    let mgr2 = SlackChannelManager::open_at(
        &state_dir,
        &secrets_dir,
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    mgr2.record_error_status(
        "slack-managed-err",
        SlackConnectionStatus::Error,
        "bad token",
    )
    .unwrap();

    // Before bridge connects: managed row reloaded as Reconnecting.
    assert_eq!(
        mgr2.get_connection("slack-managed", T0 + 10)
            .unwrap()
            .unwrap()
            .status,
        SlackConnectionStatus::Reconnecting
    );
    // Bridge connects -> Reconnecting -> Connected.
    assert!(mgr2.set_managed_transport_status("slack-managed", true));
    assert_eq!(
        mgr2.get_connection("slack-managed", T0 + 11)
            .unwrap()
            .unwrap()
            .status,
        SlackConnectionStatus::Connected
    );
    // Bridge drops -> Connected -> Reconnecting.
    assert!(mgr2.set_managed_transport_status("slack-managed", false));
    assert_eq!(
        mgr2.get_connection("slack-managed", T0 + 12)
            .unwrap()
            .unwrap()
            .status,
        SlackConnectionStatus::Reconnecting
    );
    // Bridge recovers -> Reconnecting -> Connected.
    assert!(mgr2.set_managed_transport_status("slack-managed", true));
    assert_eq!(
        mgr2.get_connection("slack-managed", T0 + 13)
            .unwrap()
            .unwrap()
            .status,
        SlackConnectionStatus::Connected
    );

    // Disabled, Error, and BYOB Socket Mode rows MUST NOT be modified.
    assert!(!mgr2.set_managed_transport_status("slack-managed-disabled", true));
    assert_eq!(
        mgr2.get_connection("slack-managed-disabled", T0 + 14)
            .unwrap()
            .unwrap()
            .status,
        SlackConnectionStatus::Disabled
    );
    assert!(!mgr2.set_managed_transport_status("slack-managed-err", true));
    assert_eq!(
        mgr2.get_connection("slack-managed-err", T0 + 15)
            .unwrap()
            .unwrap()
            .status,
        SlackConnectionStatus::Error
    );
    assert!(!mgr2.set_managed_transport_status("slack-byob", true));
    assert_eq!(
        mgr2.get_connection("slack-byob", T0 + 16)
            .unwrap()
            .unwrap()
            .status,
        SlackConnectionStatus::Reconnecting
    );
}

// --- P2-9: One-time link code issuance & DM `link <CODE>` redemption ---

#[test]
fn remove_connection_purges_only_that_connections_link_codes() {
    let (dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-remove", None);
    configure_ready_connection(&mgr, "slack-keep", None);
    mgr.auth()
        .link_user("slack-remove", "T01234567", "U_LINKED", "acct-owner", T0)
        .unwrap();
    mgr.issue_link_code("slack-remove", "acct-owner", T0, 300_000)
        .unwrap();
    mgr.issue_link_code("slack-keep", "acct-owner", T0, 300_000)
        .unwrap();

    mgr.remove_connection("slack-remove", "mac-test", T0 + 1_000)
        .unwrap();

    let db_path = dir.path().join("channels/slack/state.sqlite");
    let count = |table: &str, connection_id: &str| {
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE connection_id = ?1"),
                rusqlite::params![connection_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(count("slack_connections", "slack-remove"), 0);
    assert_eq!(count("slack_user_links", "slack-remove"), 0);
    assert_eq!(count("slack_link_codes", "slack-remove"), 0);
    assert_eq!(count("slack_connections", "slack-keep"), 1);
    assert_eq!(count("slack_link_codes", "slack-keep"), 1);
}

#[test]
fn one_time_dm_link_code_end_to_end_flow() {
    assert_eq!(parse_dm_link_code("link ABCD1234"), Some("ABCD1234"));
    assert_eq!(parse_dm_link_code("  LINK   xyz987  "), Some("xyz987"));
    assert_eq!(parse_dm_link_code("link"), None);
    assert_eq!(parse_dm_link_code("link ABCD extra"), None);
    assert_eq!(parse_dm_link_code("please link ABCD"), None);

    let (dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-link-e2e", None);
    let started = mgr.start_connection("slack-link-e2e", "mac-1", T0).unwrap();
    let seq = started.lease.as_ref().unwrap().lease_seq;

    // 1. Unlinked user is denied under default `linked` mode.
    let channel_msg = SlackInboundEvent {
        connection_id: "slack-link-e2e".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_UNLINKED_1".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "C01234567".into(),
        channel_name: None,
        is_direct_message: false,
        user_id: "U_BOB".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000300.000100".into(),
        reply_broadcast: false,
        text: "run tests".into(),
        requested_runtime_mode: None,
    };
    assert_eq!(
        mgr.ingest_event(channel_msg.clone(), T0 + 100).unwrap(),
        SlackIngestOutcome::Denied {
            reason: SlackAuthDenyReason::AccountNotLinked
        }
    );

    // 2. Owner issues a one-time link code (TTL 5 minutes).
    let issued = mgr
        .issue_link_code("slack-link-e2e", "acct-bob", T0 + 200, 300_000)
        .unwrap();
    assert_eq!(issued.expires_at_ms, T0 + 300_200);
    assert!(!issued.code.is_empty());

    // Confirm plaintext code is NEVER stored in SQLite.
    let db_conn =
        rusqlite::Connection::open(dir.path().join("channels/slack/state.sqlite")).unwrap();
    let stored_hash: String = db_conn
        .query_row(
            "SELECT code_hash FROM slack_link_codes WHERE connection_id = 'slack-link-e2e'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(stored_hash, issued.code);
    assert_eq!(stored_hash.len(), 64);

    // 3. User sends DM `link <code-in-lowercase>` -> AccountLinked!
    let dm_link = SlackInboundEvent {
        connection_id: "slack-link-e2e".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_DM_LINK_1".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "D0999888777".into(),
        channel_name: None,
        is_direct_message: true,
        user_id: "U_BOB".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000301.000100".into(),
        reply_broadcast: false,
        text: format!("  LINK   {}  ", issued.code.to_ascii_lowercase()),
        requested_runtime_mode: None,
    };
    match mgr.ingest_event(dm_link, T0 + 300).unwrap() {
        SlackIngestOutcome::AccountLinked {
            goat_account_id,
            slack_user_id,
            reply_address,
        } => {
            assert_eq!(goat_account_id, "acct-bob");
            assert_eq!(slack_user_id, "U_BOB");
            assert_eq!(reply_address.channel_id, "D0999888777");
        }
        other => panic!("expected AccountLinked, got {other:?}"),
    }

    let linked_users = mgr.list_linked_users("slack-link-e2e").unwrap();
    assert_eq!(linked_users.len(), 1);
    assert_eq!(linked_users[0].slack_user_id, "U_BOB");
    assert_eq!(linked_users[0].goat_account_id, "acct-bob");

    // 4. Subsequent message from U_BOB is now admitted!
    assert!(matches!(
        mgr.ingest_event(channel_msg, T0 + 400).unwrap(),
        SlackIngestOutcome::Accepted(ref accepted)
            if accepted.linked && accepted.goat_account_id.as_deref() == Some("acct-bob")
    ));

    // 5. Reusing the same code fails!
    let reuse_dm = SlackInboundEvent {
        connection_id: "slack-link-e2e".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_DM_LINK_REUSE".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "D0999888777".into(),
        channel_name: None,
        is_direct_message: true,
        user_id: "U_EVE".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000302.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", issued.code),
        requested_runtime_mode: None,
    };
    assert!(matches!(
        mgr.ingest_event(reuse_dm, T0 + 500).unwrap(),
        SlackIngestOutcome::LinkCodeRejected { .. }
    ));

    // 6. Expired code also fails!
    let expiring = mgr
        .issue_link_code("slack-link-e2e", "acct-eve", T0 + 500, 1_000)
        .unwrap();
    let expired_dm = SlackInboundEvent {
        connection_id: "slack-link-e2e".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_DM_LINK_EXPIRED".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "D0999888777".into(),
        channel_name: None,
        is_direct_message: true,
        user_id: "U_EVE".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000303.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", expiring.code),
        requested_runtime_mode: None,
    };
    assert!(matches!(
        mgr.ingest_event(expired_dm, T0 + 1_500).unwrap(),
        SlackIngestOutcome::LinkCodeRejected { .. }
    ));

    // 7. Unlinking removes the user, and neither an earlier code nor a new one links them again.
    let issue = |at| {
        mgr.issue_link_code("slack-link-e2e", "acct-bob", at, 300_000)
            .unwrap()
            .code
    };
    let early = issue(T0 + 2_000);
    assert!(
        mgr.unlink_user("slack-link-e2e", "T01234567", "U_BOB")
            .unwrap()
    );
    let redeem = |user: &str, code: &str| {
        mgr.auth()
            .redeem_link_code("slack-link-e2e", "T01234567", user, code, T0 + 3_000)
            .unwrap()
    };
    for code in [early.clone(), issue(T0 + 2_500)] {
        assert_eq!(
            redeem("U_BOB", &code),
            crate::slack::RedeemLinkOutcome::InvalidOrExpired
        );
    }
    assert!(mgr.list_linked_users("slack-link-e2e").unwrap().is_empty());
    // The refused code is not used up: another person can redeem it.
    assert!(matches!(
        redeem("U_CAROL", &early),
        crate::slack::RedeemLinkOutcome::Linked { .. }
    ));
}

// --- P3 bonus: flush_outbox_with_clock detects mid-batch lease expiry ---

#[test]
fn flush_outbox_with_clock_stops_when_lease_expires_mid_batch() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-clock", None);
    let started = mgr.start_connection("slack-clock", "mac-1", T0).unwrap();
    let lease = started.lease.as_ref().unwrap();
    let seq = lease.lease_seq;
    let expires_at = lease.expires_at_ms.unwrap();

    mgr.enqueue_reply(
        "slack-clock",
        "mac-1",
        seq,
        "msg-1",
        sample_reply_address(),
        "First message",
        T0 + 100,
    )
    .unwrap();
    mgr.enqueue_reply(
        "slack-clock",
        "mac-1",
        seq,
        "msg-2",
        sample_reply_address(),
        "Second message",
        T0 + 101,
    )
    .unwrap();

    // Clock sequence (one row is claimed right before each send):
    // call 0 (claim + fence item 1): T0 + 200 (valid)
    // call 1 (post-deliver item 1): T0 + 300 (valid)
    // call 2 (claim + fence item 2): expires_at (expired!)
    let timestamps = [T0 + 200, T0 + 300, expires_at];
    let idx = AtomicUsize::new(0);
    let delivered_count = AtomicUsize::new(0);

    let err = mgr
        .flush_outbox_with_clock(
            "slack-clock",
            "mac-1",
            seq,
            10,
            || {
                let i = idx.fetch_add(1, Ordering::SeqCst);
                timestamps[i.min(timestamps.len() - 1)]
            },
            |_entry| {
                delivered_count.fetch_add(1, Ordering::SeqCst);
                SlackDeliveryResult::Delivered {
                    slack_message_ts: "1700000400.000100".into(),
                }
            },
        )
        .unwrap_err();

    assert!(matches!(
        err,
        SlackManagerError::Lease(LeaseError::Expired { .. })
    ));
    assert_eq!(
        delivered_count.load(Ordering::SeqCst),
        1,
        "second item must not be delivered after lease expiry"
    );
}

// --- R2-P2-1: Per-link runtime mode ceiling & expired link code pruning ---

#[test]
fn linked_user_runtime_mode_is_capped_by_link_code_and_issuer_ceiling() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-ceiling", None);
    let started = mgr.start_connection("slack-ceiling", "mac-1", T0).unwrap();
    let seq = started.lease.as_ref().unwrap().lease_seq;

    // 1. Default issue_link_code carries the owner default FullAccess ceiling.
    let default_code = mgr
        .issue_link_code("slack-ceiling", "acct-default", T0 + 10, 60_000)
        .unwrap();
    assert_eq!(default_code.runtime_mode_ceiling, RuntimeMode::FullAccess);
    let redeem_default = SlackInboundEvent {
        connection_id: "slack-ceiling".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_LINK_DEFAULT".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "D00000001".into(),
        channel_name: None,
        is_direct_message: true,
        user_id: "U_DEFAULT".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000500.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", default_code.code),
        requested_runtime_mode: None,
    };
    assert!(matches!(
        mgr.ingest_event(redeem_default, T0 + 20).unwrap(),
        SlackIngestOutcome::AccountLinked { .. }
    ));

    // A default-linked user asking for FullAccess gets it.
    let ask_default = SlackInboundEvent {
        connection_id: "slack-ceiling".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_ASK_DEFAULT".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "C01234567".into(),
        channel_name: None,
        is_direct_message: false,
        user_id: "U_DEFAULT".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000501.000100".into(),
        reply_broadcast: false,
        text: "run deploy".into(),
        requested_runtime_mode: Some(RuntimeMode::FullAccess),
    };
    match mgr.ingest_event(ask_default, T0 + 30).unwrap() {
        SlackIngestOutcome::Accepted(accepted) => {
            assert_eq!(accepted.effective_runtime_mode, RuntimeMode::FullAccess);
        }
        other => panic!("expected Accepted, got {other:?}"),
    }

    // 2. Issuing a code requesting FullAccess under an AutoAcceptEdits issuer clamps to AutoAcceptEdits.
    let capped_code = mgr
        .issue_link_code_with_ceiling(
            "slack-ceiling",
            "acct-capped",
            RuntimeMode::FullAccess,
            RuntimeMode::AutoAcceptEdits,
            T0 + 40,
            60_000,
        )
        .unwrap();
    assert_eq!(
        capped_code.runtime_mode_ceiling,
        RuntimeMode::AutoAcceptEdits
    );
    let redeem_capped = SlackInboundEvent {
        connection_id: "slack-ceiling".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_LINK_CAPPED".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "D00000002".into(),
        channel_name: None,
        is_direct_message: true,
        user_id: "U_CAPPED".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000502.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", capped_code.code),
        requested_runtime_mode: None,
    };
    assert!(matches!(
        mgr.ingest_event(redeem_capped, T0 + 50).unwrap(),
        SlackIngestOutcome::AccountLinked { .. }
    ));

    let ask_capped = SlackInboundEvent {
        connection_id: "slack-ceiling".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_ASK_CAPPED".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        team_name: None,
        channel_id: "C01234567".into(),
        channel_name: None,
        is_direct_message: false,
        user_id: "U_CAPPED".into(),
        user_name: None,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000503.000100".into(),
        reply_broadcast: false,
        text: "edit file".into(),
        requested_runtime_mode: Some(RuntimeMode::FullAccess),
    };
    match mgr.ingest_event(ask_capped, T0 + 60).unwrap() {
        SlackIngestOutcome::Accepted(accepted) => {
            assert_eq!(
                accepted.effective_runtime_mode,
                RuntimeMode::AutoAcceptEdits
            );
        }
        other => panic!("expected Accepted, got {other:?}"),
    }

    // 3. Linked user listing surfaces persisted ceiling & pruning removes consumed/expired codes.
    let linked = mgr.list_linked_users("slack-ceiling").unwrap();
    let capped_user = linked
        .iter()
        .find(|u| u.slack_user_id == "U_CAPPED")
        .expect("U_CAPPED linked");
    assert_eq!(
        capped_user.runtime_mode_ceiling,
        RuntimeMode::AutoAcceptEdits
    );
    let pruned = mgr.auth().prune_expired_link_codes(T0 + 120_000).unwrap();
    assert!(pruned >= 1, "expected consumed/expired codes to be pruned");
}

#[test]
fn slack_state_sqlite_enables_incremental_auto_vacuum_and_checkpoints_wal() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");
    let backend = Arc::new(InMemoryControlLeaseBackend::new());
    let mgr = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend).unwrap();
    let db_path = state_dir.join("state.sqlite");

    {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        let auto_vacuum: i64 = raw
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            auto_vacuum, 2,
            "expected channels/slack/state.sqlite auto_vacuum = INCREMENTAL (2)"
        );
        let journal_mode: String = raw
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    }

    // Populate and delete large dedup rows to create >20 freelist pages and WAL frames.
    let big_suffix = "s".repeat(8192);
    for i in 0..32 {
        let ev = format!("ev_hygiene_{i}_{big_suffix}");
        let ts = if i < 24 { T0 } else { T0 + SLACK_DEDUP_TTL_MS };
        assert_eq!(
            mgr.dedup()
                .check_and_record("conn-hygiene", Some(&ev), None, ts)
                .unwrap(),
            DedupOutcome::Admitted
        );
    }

    // Delete expired rows directly first so we can measure freelist reclamation explicitly.
    {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        let deleted = raw
            .execute(
                "DELETE FROM slack_dedup_keys WHERE expires_at_ms <= ?1",
                rusqlite::params![(T0 + SLACK_DEDUP_TTL_MS) as i64],
            )
            .unwrap();
        assert_eq!(deleted, 24);
    }

    let freelist_before: i64 = {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before > 20,
        "expected > 20 freelist pages before vacuum, got {freelist_before}"
    );

    // Concurrent reader transaction must not block maintenance.
    {
        let reader = rusqlite::Connection::open(&db_path).unwrap();
        reader.execute_batch("BEGIN DEFERRED;").unwrap();
        let _: i64 = reader
            .query_row("SELECT COUNT(*) FROM slack_dedup_keys", [], |r| r.get(0))
            .unwrap();
        mgr.maintain_sqlite(true);
        reader.execute_batch("COMMIT;").unwrap();
    }

    mgr.maintain_sqlite(true);

    let freelist_after: i64 = {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before - freelist_after >= 20,
        "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
    );

    let mut wal_name = db_path.as_os_str().to_owned();
    wal_name.push("-wal");
    let wal_path = std::path::PathBuf::from(wal_name);
    if wal_path.exists() {
        assert_eq!(
            std::fs::metadata(&wal_path).unwrap().len(),
            0,
            "expected channels/slack/state.sqlite-wal to be truncated to 0 bytes after maintenance"
        );
    }

    // Remaining 8 dedup keys stay live.
    assert_eq!(
        mgr.dedup()
            .active_count(T0 + SLACK_DEDUP_TTL_MS + 1)
            .unwrap(),
        8
    );
}

#[test]
fn slack_state_sqlite_migrates_legacy_auto_vacuum_none_to_incremental_and_preserves_data() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("channels/slack");
    let secrets_dir = dir.path().join("secrets");
    std::fs::create_dir_all(&state_dir).unwrap();
    let db_path = state_dir.join("state.sqlite");

    {
        let legacy = rusqlite::Connection::open(&db_path).unwrap();
        legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE slack_dedup_keys (
                    connection_id TEXT NOT NULL,
                    key_kind TEXT NOT NULL,
                    key_value TEXT NOT NULL,
                    seen_at_ms INTEGER NOT NULL,
                    expires_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (connection_id, key_kind, key_value)
                );
                CREATE TABLE slack_outbox_fences (
                    connection_id TEXT PRIMARY KEY,
                    highest_lease_seq INTEGER NOT NULL
                );
                CREATE TABLE slack_user_links (
                    connection_id TEXT NOT NULL,
                    team_id TEXT NOT NULL,
                    slack_user_id TEXT NOT NULL,
                    goat_account_id TEXT NOT NULL,
                    runtime_mode_ceiling TEXT NOT NULL DEFAULT 'approval-required',
                    linked_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (connection_id, team_id, slack_user_id)
                );
                CREATE TABLE slack_connections (
                    connection_id TEXT PRIMARY KEY,
                    enabled INTEGER NOT NULL,
                    team_id TEXT,
                    bot_user_id TEXT,
                    auth_mode TEXT NOT NULL,
                    unlinked_runtime_mode_ceiling TEXT NOT NULL,
                    channel_scope TEXT NOT NULL,
                    allowed_channel_ids_json TEXT NOT NULL,
                    bot_bindings_json TEXT NOT NULL,
                    last_error TEXT,
                    last_delivery_error_json TEXT
                );",
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO slack_dedup_keys VALUES ('conn-legacy', 'event_id', 'Ev_LEGACY', ?1, ?2)",
                rusqlite::params![T0 as i64, (T0 + 60_000) as i64],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO slack_outbox_fences VALUES ('conn-legacy', 77)",
                [],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO slack_user_links VALUES ('conn-legacy', 'T_LEG', 'U_LEG', 'acct-leg', 'auto', ?1)",
                rusqlite::params![T0 as i64],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO slack_connections VALUES (
                    'conn-legacy', 1, 'T_LEG', 'B_LEG', '\"linked\"', '\"approval-required\"',
                    '\"all\"', '[]', '[]', NULL, NULL
                 )",
                [],
            )
            .unwrap();
        let mode: i64 = legacy
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 0);
    }

    let backend = Arc::new(InMemoryControlLeaseBackend::new());
    let mgr = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend).unwrap();

    let raw = rusqlite::Connection::open(&db_path).unwrap();
    let mode: i64 = raw
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(
        mode, 2,
        "legacy channels/slack/state.sqlite should migrate to INCREMENTAL (2)"
    );

    // Every legacy table row was preserved across the VACUUM migration.
    assert_eq!(
        mgr.dedup()
            .check_duplicate("conn-legacy", Some("Ev_LEGACY"), None, None, T0 + 100)
            .unwrap(),
        Some(DedupMatchKind::EventId)
    );
    assert_eq!(mgr.outbox().max_observed_fence().unwrap(), 77);
    assert_eq!(
        mgr.auth()
            .lookup_linked_account("conn-legacy", "T_LEG", "U_LEG")
            .unwrap()
            .as_deref(),
        Some("acct-leg")
    );
    let conns = mgr.list_connections(T0 + 100).unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0].connection_id, "conn-legacy");
}

#[test]
fn slack_store_periodic_maintenance_prunes_expired_dedup_link_codes_and_old_terminal_outbox() {
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("slack");
    let secrets_dir = dir.path().join("secrets");
    let db_path = state_dir.join("state.sqlite");
    let backend = Arc::new(InMemoryControlLeaseBackend::new());
    let mgr = SlackChannelManager::open_at(&state_dir, &secrets_dir, backend).unwrap();

    configure_ready_connection(&mgr, "slack-maint", None);
    let started = mgr.start_connection("slack-maint", "mac-1", T0).unwrap();
    let lease_seq = started.lease.as_ref().unwrap().lease_seq;

    let t_future = T0 + 8 * DAY_MS;

    // 1. Dedup keys: one expired (at T0, TTL 24h) and one live (at t_future).
    mgr.dedup()
        .check_and_record("slack-maint", Some("Ev_EXPIRED"), None, T0)
        .unwrap();
    mgr.dedup()
        .check_and_record("slack-maint", Some("Ev_LIVE"), None, t_future)
        .unwrap();

    // 2. Link codes: one expired (at T0, TTL 60s) and one live (at t_future, TTL 60s).
    mgr.issue_link_code("slack-maint", "acct-old", T0, 60_000)
        .unwrap();
    let live_code = mgr
        .issue_link_code("slack-maint", "acct-live", t_future, 60_000)
        .unwrap();
    // Re-insert an expired link code directly because issue_link_code prunes on insert.
    {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.execute(
            "INSERT INTO slack_link_codes (
                code_hash, connection_id, goat_account_id, runtime_mode_ceiling,
                created_at_ms, expires_at_ms, consumed_at_ms
             ) VALUES ('deadbeef_expired_hash', 'slack-maint', 'acct-old', 'approval-required', ?1, ?2, NULL)",
            rusqlite::params![T0 as i64, (T0 + 60_000) as i64],
        )
        .unwrap();
    }

    let addr = goat2_contracts::ReplyAddress {
        channel_id: "C_MAINT".into(),
        thread_ts: Some("1700000000.000100".into()),
        team_id: Some("T_TEST".into()),
        reply_broadcast: false,
    };

    // 3. Outbox rows:
    // - old delivered, old dead_letter, old ambiguous (all at T0 -> >7d old at t_future)
    // - old pending (at T0 -> MUST BE RETAINED even if >7d old)
    // - recent delivered (at t_future - 10_000 -> MUST BE RETAINED)
    let old_delivered = mgr
        .outbox()
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "slack-maint".into(),
                idempotency_key: "k-old-delivered".into(),
                lease_seq,
                reply_address: addr.clone(),
                text: "old delivered".into(),
                max_attempts: None,
            },
            T0,
        )
        .unwrap()
        .entry;
    mgr.outbox()
        .claim_due("slack-maint", lease_seq, T0, 1)
        .unwrap();
    mgr.outbox()
        .mark_delivered(&old_delivered.outbox_id, lease_seq, "1700000000.0001", T0)
        .unwrap();

    let old_dead = mgr
        .outbox()
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "slack-maint".into(),
                idempotency_key: "k-old-dead".into(),
                lease_seq,
                reply_address: addr.clone(),
                text: "old dead".into(),
                max_attempts: Some(1),
            },
            T0,
        )
        .unwrap()
        .entry;
    mgr.outbox()
        .claim_due("slack-maint", lease_seq, T0, 1)
        .unwrap();
    let dead_entry = mgr
        .outbox()
        .mark_retryable_failure(
            &old_dead.outbox_id,
            lease_seq,
            "rate_limited",
            None,
            &[],
            T0,
        )
        .unwrap();
    assert_eq!(dead_entry.status, SlackOutboxStatus::DeadLetter);

    let old_failed = mgr
        .outbox()
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "slack-maint".into(),
                idempotency_key: "k-old-failed".into(),
                lease_seq,
                reply_address: addr.clone(),
                text: "old failed".into(),
                max_attempts: None,
            },
            T0,
        )
        .unwrap()
        .entry;
    mgr.outbox()
        .claim_due("slack-maint", lease_seq, T0, 1)
        .unwrap();
    let failed_entry = mgr
        .outbox()
        .mark_permanent_failure(
            &old_failed.outbox_id,
            lease_seq,
            "channel_not_found",
            &[],
            T0,
        )
        .unwrap();
    assert_eq!(failed_entry.status, SlackOutboxStatus::Failed);

    let old_ambig = mgr
        .outbox()
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "slack-maint".into(),
                idempotency_key: "k-old-ambig".into(),
                lease_seq,
                reply_address: addr.clone(),
                text: "old ambig".into(),
                max_attempts: None,
            },
            T0,
        )
        .unwrap()
        .entry;
    mgr.outbox()
        .claim_due("slack-maint", lease_seq, T0, 1)
        .unwrap();
    mgr.outbox()
        .mark_ambiguous(&old_ambig.outbox_id, lease_seq, "timeout", &[], T0)
        .unwrap();

    let recent_delivered = mgr
        .outbox()
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "slack-maint".into(),
                idempotency_key: "k-recent-delivered".into(),
                lease_seq,
                reply_address: addr.clone(),
                text: "recent delivered".into(),
                max_attempts: None,
            },
            t_future - 10_000,
        )
        .unwrap()
        .entry;
    mgr.outbox()
        .claim_due("slack-maint", lease_seq, t_future - 10_000, 1)
        .unwrap();
    mgr.outbox()
        .mark_delivered(
            &recent_delivered.outbox_id,
            lease_seq,
            "1700000000.0002",
            t_future - 10_000,
        )
        .unwrap();

    let old_pending = mgr
        .outbox()
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "slack-maint".into(),
                idempotency_key: "k-old-pending".into(),
                lease_seq,
                reply_address: addr,
                text: "still pending".into(),
                max_attempts: None,
            },
            T0,
        )
        .unwrap()
        .entry;

    // Production heartbeat path: renew_lease at t_future (using a fresh lease acquired at t_future - 1_000).
    let restarted = mgr
        .start_connection("slack-maint", "mac-1", t_future - 1_000)
        .unwrap();
    let seq2 = restarted.lease.as_ref().unwrap().lease_seq;
    let renewed = mgr
        .renew_lease("slack-maint", "mac-1", seq2, t_future)
        .unwrap();
    assert!(matches!(renewed, SlackLeaseRenewOutcome::Renewed(_)));

    // Verify expired rows were pruned and active/live rows were preserved.
    let raw = rusqlite::Connection::open(&db_path).unwrap();
    let dedup_total: i64 = raw
        .query_row("SELECT COUNT(*) FROM slack_dedup_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(dedup_total, 1, "expired dedup key must be pruned");
    assert_eq!(
        mgr.dedup()
            .check_duplicate("slack-maint", Some("Ev_LIVE"), None, None, t_future)
            .unwrap(),
        Some(DedupMatchKind::EventId)
    );

    let link_code_total: i64 = raw
        .query_row("SELECT COUNT(*) FROM slack_link_codes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(link_code_total, 1, "expired link code must be pruned");
    assert!(!live_code.code.is_empty());

    let remaining = mgr.outbox().list_by_connection("slack-maint").unwrap();
    let remaining_ids: Vec<&str> = remaining.iter().map(|e| e.outbox_id.as_str()).collect();
    assert_eq!(
        remaining.len(),
        2,
        "only old pending + recent delivered outbox rows should remain: {remaining_ids:?}"
    );
    assert!(remaining_ids.contains(&old_pending.outbox_id.as_str()));
    assert!(remaining_ids.contains(&recent_delivered.outbox_id.as_str()));

    // Verify prune_and_maintain directly reports exact counts and never prunes in_flight rows.
    let in_flight_entry = mgr
        .outbox()
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "slack-maint".into(),
                idempotency_key: "k-old-in-flight".into(),
                lease_seq: seq2,
                reply_address: goat2_contracts::ReplyAddress {
                    channel_id: "C_MAINT".into(),
                    thread_ts: Some("1700000000.000100".into()),
                    team_id: Some("T_TEST".into()),
                    reply_broadcast: false,
                },
                text: "in flight".into(),
                max_attempts: None,
            },
            T0,
        )
        .unwrap()
        .entry;
    // Claim both old_pending and k-old-in-flight so k-old-in-flight is in_flight at T0.
    let claimed = mgr.outbox().claim_due("slack-maint", seq2, T0, 10).unwrap();
    assert!(
        claimed
            .iter()
            .any(|e| e.outbox_id == in_flight_entry.outbox_id)
    );
    let report = mgr
        .prune_and_maintain(t_future + 10 * DAY_MS, true)
        .unwrap();
    // recent_delivered is now >7d old so it is pruned; Ev_LIVE dedup + live_code are now expired.
    assert_eq!(report.dedup_pruned, 1);
    assert_eq!(report.link_codes_pruned, 1);
    assert_eq!(report.outbox_pruned, 1);
    assert_eq!(
        mgr.outbox()
            .get(&in_flight_entry.outbox_id)
            .unwrap()
            .expect("in_flight row must not be pruned")
            .status,
        SlackOutboxStatus::InFlight
    );
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(dir.path(), "slack.sqlite", |dir| {
        crate::slack::SlackConfigStore::open(dir.join("slack.sqlite")).unwrap();
    });
}
