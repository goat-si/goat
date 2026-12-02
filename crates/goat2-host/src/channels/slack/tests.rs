use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{
    BotId, InputSource, ReplyAddress, RuntimeMode, SLACK_BOT_BINDING_LIMIT, SlackAuthMode,
    SlackBotBinding, SlackChannelScope, SlackConnectionStatus, SlackOutboxStatus,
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

const T0: u64 = 1_700_000_000_000;

fn sample_reply_address() -> ReplyAddress {
    ReplyAddress {
        channel_id: "C01234567".into(),
        thread_ts: Some("1700000000.000100".into()),
        team_id: Some("T01234567".into()),
        reply_broadcast: false,
    }
}

fn new_test_manager() -> (TempDir, SlackChannelManager) {
    let dir = TempDir::new().expect("tempdir");
    let backend = Arc::new(InMemoryControlLeaseBackend::new());
    let mgr = SlackChannelManager::open_at(
        dir.path().join("channels/slack"),
        dir.path().join("secrets"),
        backend,
    )
    .expect("open manager");
    (dir, mgr)
}

fn fake_token(prefix: &str, body: &str) -> String {
    format!("{prefix}-{body}")
}

fn configure_ready_connection(
    mgr: &SlackChannelManager,
    connection_id: &str,
    auth_mode: Option<SlackAuthMode>,
) {
    mgr.configure_connection(
        SlackConfigureRequest {
            connection_id: connection_id.into(),
            enabled: true,
            credentials: Some(SlackCredentialsUpdate {
                app_token: Some(fake_token(
                    "xapp",
                    "1-A0123456789-9999999999999-abcdef1234567890",
                )),
                bot_token: Some(fake_token(
                    "xoxb",
                    "123456789012-1234567890123-SecretBotTokenVal",
                )),
                signing_secret: Some("signsec-super-secret-value-987654321".into()),
                clear_credentials: false,
            }),
            team_id: Some("T01234567".into()),
            bot_user_id: Some("U0BOT".into()),
            auth_mode,
            unlinked_runtime_mode_ceiling: None,
            channel_scope: Some(SlackChannelScope::Listed),
            allowed_channel_ids: Some(vec!["C01234567".into()]),
            bot_bindings: Some(vec![SlackBotBinding {
                channel_id: "C01234567".into(),
                bot_id: BotId::from("bot-ops"),
            }]),
        },
        T0,
    )
    .expect("configure connection");
}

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

    // New holder with lease_seq 3 settles stale in-flight row from lease_seq 2 as non-retryable
    // dead_letter (ambiguous failover) so it is NEVER auto-retried / duplicated.
    assert_eq!(
        ledger
            .requeue_stale_in_flight("conn-1", 3, T0 + 51_000)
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

    // Reopen from disk and confirm the stale in-flight row is dead_letter with ambiguous error
    // and is NOT reclaimed by claim_due under lease_seq 3.
    drop(ledger);
    let reopened = SlackOutboxLedger::open(&db_path).unwrap();
    let reclaimed = reopened.claim_due("conn-1", 3, T0 + 51_200, 10).unwrap();
    assert!(reclaimed.is_empty());
    let settled = reopened.get(&second.entry.outbox_id).unwrap().unwrap();
    assert_eq!(settled.status, SlackOutboxStatus::DeadLetter);
    assert!(
        settled
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("ambiguous")),
        "expected ambiguous failover reason, got {:?}",
        settled.last_error
    );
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

    let valid_bindings = vec![SlackBotBinding {
        channel_id: "C1".into(),
        bot_id: BotId::from("bot-a"),
    }];
    validate_bot_bindings(&valid_bindings).unwrap();
    assert_eq!(
        resolve_bot_binding(&valid_bindings, "C1"),
        Some(BotId::from("bot-a"))
    );
    assert_eq!(resolve_bot_binding(&valid_bindings, "C2"), None);

    // Linked-default config denies unlinked users.
    let mut cfg = goat2_contracts::SlackConnectionConfig {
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

    // Start acquires lease and sets Connecting (honest until a live sidecar confirms Connected).
    let started = mgr.start_connection("slack-main", "mac-1", T0).unwrap();
    assert_eq!(started.status, SlackConnectionStatus::Connecting);
    let lease1 = started.lease.as_ref().expect("lease present");
    assert!(lease1.active);
    let seq1 = lease1.lease_seq;

    let ping_connecting = mgr.test_ping("slack-main", T0 + 50).unwrap();
    assert!(!ping_connecting.ready);

    // Once the live sidecar reports Connected, test_ping reports ready.
    mgr.mark_status("slack-main", SlackConnectionStatus::Connected, None)
        .unwrap();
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

    // Reconnect bumps lease_seq strictly monotonically and clears transient error (status Connecting).
    let reconnected = mgr
        .reconnect_connection("slack-main", "mac-1", T0 + 500)
        .unwrap();
    assert_eq!(reconnected.status, SlackConnectionStatus::Connecting);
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
        channel_id: "C01234567".into(),
        is_direct_message: false,
        user_id: "U_ALICE".into(),
        thread_ts: Some("1700000000.000100".into()),
        message_ts: "1700000001.000200".into(),
        reply_broadcast: false,
        text: "deploy staging".into(),
        requested_runtime_mode: Some(RuntimeMode::FullAccess),
        from_me: false,
        is_bot_message: false,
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
    assert!(enq.created);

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
    assert_eq!(started2.status, SlackConnectionStatus::Connecting);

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
    assert!(enq.created);
    assert_eq!(enq.entry.lease_seq, seq_after_restart);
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
        channel_id: "C01234567".into(),
        user_id: "U_ALICE".into(),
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
        channel_id: "C01234567".into(),
        is_direct_message: false,
        user_id: "U_ALICE".into(),
        thread_ts: None,
        message_ts: "1700000100.000500".into(),
        reply_broadcast: false,
        text: "status check".into(),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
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
        channel_id: "C01234567".into(),
        is_direct_message: false,
        user_id: "U_NEW".into(),
        thread_ts: None,
        message_ts: "1700000200.000100".into(),
        reply_broadcast: false,
        text: "hello after linking".into(),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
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
                connection_id: "slack-verify".into(),
                enabled: true,
                credentials: Some(SlackCredentialsUpdate {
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

    // test_ping succeeds with valid verifier once live sidecar reports Connected.
    valid_mgr
        .start_connection("slack-verify", "mac-1", T0 + 20)
        .unwrap();
    valid_mgr
        .mark_status("slack-verify", SlackConnectionStatus::Connected, None)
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
                connection_id: "slack-bad".into(),
                enabled: true,
                credentials: Some(SlackCredentialsUpdate {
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
            connection_id: "slack-persist".into(),
            enabled: true,
            credentials: Some(SlackCredentialsUpdate {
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

// --- P2-9: One-time link code issuance & DM `link <CODE>` redemption ---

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
        channel_id: "C01234567".into(),
        is_direct_message: false,
        user_id: "U_BOB".into(),
        thread_ts: None,
        message_ts: "1700000300.000100".into(),
        reply_broadcast: false,
        text: "run tests".into(),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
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
        channel_id: "D0999888777".into(),
        is_direct_message: true,
        user_id: "U_BOB".into(),
        thread_ts: None,
        message_ts: "1700000301.000100".into(),
        reply_broadcast: false,
        text: format!("  LINK   {}  ", issued.code.to_ascii_lowercase()),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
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
        channel_id: "D0999888777".into(),
        is_direct_message: true,
        user_id: "U_EVE".into(),
        thread_ts: None,
        message_ts: "1700000302.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", issued.code),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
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
        channel_id: "D0999888777".into(),
        is_direct_message: true,
        user_id: "U_EVE".into(),
        thread_ts: None,
        message_ts: "1700000303.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", expiring.code),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
    };
    assert!(matches!(
        mgr.ingest_event(expired_dm, T0 + 1_500).unwrap(),
        SlackIngestOutcome::LinkCodeRejected { .. }
    ));

    // 7. Unlinking removes the user cleanly.
    assert!(
        mgr.unlink_user("slack-link-e2e", "T01234567", "U_BOB")
            .unwrap()
    );
    assert!(mgr.list_linked_users("slack-link-e2e").unwrap().is_empty());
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

    // Clock sequence:
    // call 0 (claim): T0 + 200 (valid)
    // call 1 (pre-deliver item 1): T0 + 300 (valid)
    // call 2 (post-deliver item 1): T0 + 400 (valid)
    // call 3 (pre-deliver item 2): expires_at (expired!)
    let timestamps = [T0 + 200, T0 + 300, T0 + 400, expires_at];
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

    // 1. Default issue_link_code carries fail-closed ApprovalRequired ceiling.
    let default_code = mgr
        .issue_link_code("slack-ceiling", "acct-default", T0 + 10, 60_000)
        .unwrap();
    assert_eq!(
        default_code.runtime_mode_ceiling,
        RuntimeMode::ApprovalRequired
    );
    let redeem_default = SlackInboundEvent {
        connection_id: "slack-ceiling".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_LINK_DEFAULT".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        channel_id: "D00000001".into(),
        is_direct_message: true,
        user_id: "U_DEFAULT".into(),
        thread_ts: None,
        message_ts: "1700000500.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", default_code.code),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
    };
    assert!(matches!(
        mgr.ingest_event(redeem_default, T0 + 20).unwrap(),
        SlackIngestOutcome::AccountLinked { .. }
    ));

    // Requesting FullAccess as default-linked user is capped at ApprovalRequired!
    let ask_default = SlackInboundEvent {
        connection_id: "slack-ceiling".into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some("Ev_ASK_DEFAULT".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        channel_id: "C01234567".into(),
        is_direct_message: false,
        user_id: "U_DEFAULT".into(),
        thread_ts: None,
        message_ts: "1700000501.000100".into(),
        reply_broadcast: false,
        text: "run deploy".into(),
        requested_runtime_mode: Some(RuntimeMode::FullAccess),
        from_me: false,
        is_bot_message: false,
    };
    match mgr.ingest_event(ask_default, T0 + 30).unwrap() {
        SlackIngestOutcome::Accepted(accepted) => {
            assert_eq!(
                accepted.effective_runtime_mode,
                RuntimeMode::ApprovalRequired
            );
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
        channel_id: "D00000002".into(),
        is_direct_message: true,
        user_id: "U_CAPPED".into(),
        thread_ts: None,
        message_ts: "1700000502.000100".into(),
        reply_broadcast: false,
        text: format!("link {}", capped_code.code),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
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
        channel_id: "C01234567".into(),
        is_direct_message: false,
        user_id: "U_CAPPED".into(),
        thread_ts: None,
        message_ts: "1700000503.000100".into(),
        reply_broadcast: false,
        text: "edit file".into(),
        requested_runtime_mode: Some(RuntimeMode::FullAccess),
        from_me: false,
        is_bot_message: false,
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

// =========================================================================
// CORE-P8-SLACK-WIRE tests: OpenRaft lease backend, self-loop / spent_sends,
// failover non-retryable dead_letter + Ambiguous, and Host reply loop
// =========================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openraft_control_lease_backend_active_node_and_disabled_fallback() {
    use std::time::Duration;

    use super::lease::OpenRaftControlLeaseBackend;
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};

    // 1. Disabled control plane -> clean fallback to InMemoryControlLeaseBackend preserving seed_min_fence.
    let disabled_cp = ControlPlaneHandle::disabled();
    let fallback_backend = Arc::new(OpenRaftControlLeaseBackend::new(disabled_cp));
    assert!(!fallback_backend.is_raft_active());
    fallback_backend.seed_min_fence(41);
    let fallback_coord = SlackLeaseCoordinator::new(fallback_backend);
    let lease = fallback_coord.acquire("conn-fb", "mac-local", T0).unwrap();
    assert_eq!(lease.lease_seq, 42);
    assert!(lease.active);
    fallback_coord
        .verify_fence("conn-fb", "mac-local", 42, T0 + 1_000)
        .unwrap();

    // 2. Failed control plane -> fail-closed (never silently falls back to in-memory).
    let failed_cp = ControlPlaneHandle::failed("corrupt control log".into());
    let failed_backend = Arc::new(OpenRaftControlLeaseBackend::new(failed_cp));
    let failed_coord = SlackLeaseCoordinator::new(failed_backend);
    assert!(matches!(
        failed_coord.acquire("conn-fail", "mac-local", T0),
        Err(LeaseError::Backend(_))
    ));

    // 3. Active single-node OpenRaft ControlPlaneHandle -> real Raft propose/read/check_fence.
    let dir = TempDir::new().expect("tempdir");
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
        dir.path().to_path_buf(),
        "mac-raft-1".into(),
    ))
    .await
    .expect("start standalone control plane");
    cp.wait_for_leader(Duration::from_secs(10))
        .await
        .expect("single-node leader elected");

    let raft_backend = Arc::new(OpenRaftControlLeaseBackend::new(Arc::clone(&cp)));
    assert!(raft_backend.is_raft_active());
    let raft_coord =
        SlackLeaseCoordinator::new(Arc::clone(&raft_backend) as Arc<dyn SlackLeaseBackend>);

    let now = super::runtime::now_ms();
    let l1 = raft_coord
        .acquire("conn-raft", "mac-raft-1", now)
        .expect("acquire lease via OpenRaft");
    assert!(l1.active);
    assert!(l1.lease_seq >= 1);

    // Another machine cannot steal while active.
    assert!(matches!(
        raft_coord.acquire("conn-raft", "mac-raft-2", now),
        Err(LeaseError::HeldByOther { ref holder, .. }) if holder == "mac-raft-1"
    ));

    // Linearizable leader fence check succeeds for active holder and fails for wrong holder / stale seq.
    assert!(
        raft_backend
            .check_fence_linearizable("conn-raft", "mac-raft-1", l1.lease_seq, now)
            .await
            .unwrap()
    );
    assert!(
        !raft_backend
            .check_fence_linearizable("conn-raft", "mac-raft-2", l1.lease_seq, now)
            .await
            .unwrap()
    );

    // Renew and release via OpenRaft, then reacquire gets strictly higher Raft log index fence.
    let renewed = raft_coord
        .renew("conn-raft", "mac-raft-1", l1.lease_seq, now + 100)
        .expect("renew lease via OpenRaft");
    assert_eq!(renewed.lease_seq, l1.lease_seq);

    raft_coord
        .release("conn-raft", "mac-raft-1", l1.lease_seq, now + 200)
        .expect("release lease via OpenRaft");
    let l2 = raft_coord
        .acquire("conn-raft", "mac-raft-2", now + 300)
        .expect("second holder acquires after release");
    assert!(l2.lease_seq > l1.lease_seq);

    cp.shutdown().await;
}

#[test]
fn host_self_loop_guard_and_spent_sends_echo_dedup() {
    use super::SlackSelfLoopReason;

    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-loop", Some(SlackAuthMode::Workspace));
    let started = mgr.start_connection("slack-loop", "mac-1", T0).unwrap();
    let seq = started.lease.as_ref().unwrap().lease_seq;

    let make_event =
        |user_id: &str, message_ts: &str, from_me: bool, is_bot: bool| SlackInboundEvent {
            connection_id: "slack-loop".into(),
            holder_machine_id: "mac-1".into(),
            lease_seq: seq,
            event_id: Some(format!("Ev_{message_ts}")),
            client_msg_id: None,
            team_id: "T01234567".into(),
            channel_id: "C01234567".into(),
            is_direct_message: false,
            user_id: user_id.into(),
            thread_ts: Some("1700000000.000100".into()),
            message_ts: message_ts.into(),
            reply_broadcast: false,
            text: "hello".into(),
            requested_runtime_mode: None,
            from_me,
            is_bot_message: is_bot,
        };

    // 1. Own bot_user_id (case-insensitive trimmed) -> IgnoredSelfLoop(OwnBotUser).
    assert_eq!(
        mgr.ingest_event(
            make_event(" u0bot ", "1700000010.000001", false, false),
            T0 + 10
        )
        .unwrap(),
        SlackIngestOutcome::IgnoredSelfLoop {
            reason: SlackSelfLoopReason::OwnBotUser
        }
    );

    // 2. Explicit from_me -> IgnoredSelfLoop(FromMe).
    assert_eq!(
        mgr.ingest_event(
            make_event("U_HUMAN", "1700000010.000002", true, false),
            T0 + 20
        )
        .unwrap(),
        SlackIngestOutcome::IgnoredSelfLoop {
            reason: SlackSelfLoopReason::FromMe
        }
    );

    // 3. Bot message flag -> IgnoredSelfLoop(BotMessage).
    assert_eq!(
        mgr.ingest_event(
            make_event("U_OTHER_BOT", "1700000010.000003", false, true),
            T0 + 30
        )
        .unwrap(),
        SlackIngestOutcome::IgnoredSelfLoop {
            reason: SlackSelfLoopReason::BotMessage
        }
    );

    // 4. Outbound delivery records spent_send; inbound echo with that message_ts is immediately
    //    rejected as IgnoredSelfLoop(SpentSendEcho), even if user_id looks human!
    mgr.enqueue_reply(
        "slack-loop",
        "mac-1",
        seq,
        "idem-reply-1",
        sample_reply_address(),
        "Bot reply text",
        T0 + 40,
    )
    .unwrap();
    let flushed = mgr
        .flush_outbox("slack-loop", "mac-1", seq, T0 + 50, 10, |_| {
            SlackDeliveryResult::Delivered {
                slack_message_ts: "1700000050.000999".into(),
            }
        })
        .unwrap();
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].status, SlackOutboxStatus::Delivered);

    assert_eq!(
        mgr.ingest_event(
            make_event("U_HUMAN", "1700000050.000999", false, false),
            T0 + 60
        )
        .unwrap(),
        SlackIngestOutcome::IgnoredSelfLoop {
            reason: SlackSelfLoopReason::SpentSendEcho
        }
    );

    // 5. Normal human message with fresh message_ts is accepted cleanly.
    assert!(matches!(
        mgr.ingest_event(
            make_event("U_HUMAN", "1700000060.000111", false, false),
            T0 + 70
        )
        .unwrap(),
        SlackIngestOutcome::Accepted(_)
    ));

    // 6. Expiry pruning clears spent_sends after TTL.
    let pruned = mgr
        .dedup()
        .prune_expired(T0 + 50 + SLACK_DEDUP_TTL_MS + 1)
        .unwrap();
    assert!(pruned >= 1);
    assert!(
        !mgr.dedup()
            .is_spent_send(
                "slack-loop",
                "C01234567",
                "1700000050.000999",
                T0 + 50 + SLACK_DEDUP_TTL_MS + 1,
            )
            .unwrap()
    );
}

#[test]
fn failover_in_flight_and_ambiguous_delivery_are_non_retryable_dead_letter() {
    use super::SlackSelfLoopReason;

    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-failover", Some(SlackAuthMode::Workspace));
    let s1 = mgr.start_connection("slack-failover", "mac-1", T0).unwrap();
    let seq1 = s1.lease.as_ref().unwrap().lease_seq;

    // 1. Enqueue reply A and claim it into in_flight under lease 1, then simulate crash/failover.
    let enq_a = mgr
        .enqueue_reply(
            "slack-failover",
            "mac-1",
            seq1,
            "idem-failover-a",
            sample_reply_address(),
            "Do not duplicate on failover",
            T0 + 100,
        )
        .unwrap();
    let claimed = mgr
        .outbox()
        .claim_due("slack-failover", seq1, T0 + 100, 10)
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].status, SlackOutboxStatus::InFlight);

    // Lease 1 expires; mac-2 takes over at T0 + 20_000 -> start_connection calls requeue_stale_in_flight.
    let s2 = mgr
        .start_connection("slack-failover", "mac-2", T0 + 20_000)
        .unwrap();
    let seq2 = s2.lease.as_ref().unwrap().lease_seq;
    assert!(seq2 > seq1);

    let after_failover = mgr.outbox().get(&enq_a.entry.outbox_id).unwrap().unwrap();
    assert_eq!(after_failover.status, SlackOutboxStatus::DeadLetter);
    assert!(
        after_failover
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("ambiguous")),
        "expected ambiguous failover error, got {:?}",
        after_failover.last_error
    );

    // Flushing under mac-2 must NOT retry or re-deliver reply A!
    let deliver_calls = AtomicUsize::new(0);
    let flushed = mgr
        .flush_outbox("slack-failover", "mac-2", seq2, T0 + 20_100, 10, |_| {
            deliver_calls.fetch_add(1, Ordering::SeqCst);
            SlackDeliveryResult::Delivered {
                slack_message_ts: "1700020100.000100".into(),
            }
        })
        .unwrap();
    assert!(flushed.is_empty());
    assert_eq!(deliver_calls.load(Ordering::SeqCst), 0);

    // 2. Ambiguous (partial_unknown) delivery outcome transitions directly to non-retryable dead_letter
    //    AND records any already-delivered chunk timestamps into spent_sends.
    let enq_b = mgr
        .enqueue_reply(
            "slack-failover",
            "mac-2",
            seq2,
            "idem-partial-b",
            sample_reply_address(),
            "Multi-chunk reply",
            T0 + 20_200,
        )
        .unwrap();
    let res_b = mgr
        .flush_outbox("slack-failover", "mac-2", seq2, T0 + 20_300, 10, |_| {
            SlackDeliveryResult::Ambiguous {
                code: "partial_unknown".into(),
                message: "chunk 2 timed out after chunk 1 posted with xoxb-secret-token-123456"
                    .into(),
                delivered_timestamps: vec!["1700020300.000111".into()],
            }
        })
        .unwrap();
    assert_eq!(res_b.len(), 1);
    assert_eq!(res_b[0].outbox_id, enq_b.entry.outbox_id);
    assert_eq!(res_b[0].status, SlackOutboxStatus::DeadLetter);
    assert!(
        !res_b[0]
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("xoxb-secret-token-123456")
    );

    // Subsequent flush does NOT retry the dead-lettered ambiguous row.
    let retry_calls = AtomicUsize::new(0);
    let second_flush = mgr
        .flush_outbox("slack-failover", "mac-2", seq2, T0 + 25_000, 10, |_| {
            retry_calls.fetch_add(1, Ordering::SeqCst);
            SlackDeliveryResult::Delivered {
                slack_message_ts: "1700025000.000100".into(),
            }
        })
        .unwrap();
    assert!(second_flush.is_empty());
    assert_eq!(retry_calls.load(Ordering::SeqCst), 0);

    // Partial chunk timestamp was recorded in spent_sends so its echo is rejected.
    let echo = SlackInboundEvent {
        connection_id: "slack-failover".into(),
        holder_machine_id: "mac-2".into(),
        lease_seq: seq2,
        event_id: Some("Ev_PARTIAL_ECHO".into()),
        client_msg_id: None,
        team_id: "T01234567".into(),
        channel_id: "C01234567".into(),
        is_direct_message: false,
        user_id: "U_HUMAN".into(),
        thread_ts: Some("1700000000.000100".into()),
        message_ts: "1700020300.000111".into(),
        reply_broadcast: false,
        text: "partial chunk echo".into(),
        requested_runtime_mode: None,
        from_me: false,
        is_bot_message: false,
    };
    assert_eq!(
        mgr.ingest_event(echo, T0 + 20_400).unwrap(),
        SlackIngestOutcome::IgnoredSelfLoop {
            reason: SlackSelfLoopReason::SpentSendEcho
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slack_reply_loop_enqueues_assistant_reply_with_deterministic_idempotency_key() {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, ThreadKind};

    use crate::core::actor::{Msg, NewInput};
    use crate::core::commands::{NewThread, create_thread};
    use crate::core::{Host, HostOptions};
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let dir = TempDir::new().expect("tempdir");
    let (lane_store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "test-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript {
        turn_ms: 10,
        ..FakeScript::default()
    }));
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
    factories.insert("codex".into(), fake);

    let host = Host::open_with_factories(
        opts,
        store,
        factories,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Configure & activate a Slack connection on this host (no external sidecar needed).
    let slack = host.slack_runtime();
    slack.set_sidecar_factory(None);
    let saved = slack
        .save_settings(SlackConfigureRequest {
            connection_id: "default".into(),
            enabled: true,
            credentials: Some(SlackCredentialsUpdate {
                app_token: Some(fake_token("xapp", "1-A123-456-replyloop")),
                bot_token: Some(fake_token("xoxb", "123-456-replyloop")),
                signing_secret: None,
                clear_credentials: false,
            }),
            team_id: Some("T01REPLY".into()),
            bot_user_id: Some("U01BOT".into()),
            auth_mode: Some(SlackAuthMode::Workspace),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(SlackChannelScope::All),
            allowed_channel_ids: Some(Vec::new()),
            bot_bindings: Some(Vec::new()),
        })
        .await
        .expect("save slack settings");
    assert_eq!(saved.status, SlackConnectionStatus::Connecting);

    // Create a thread and send a turn triggered by InputSource::Slack.
    let card = create_thread(
        &host,
        None,
        NewThread {
            kind: ThreadKind::User,
            title: "Slack reply loop test".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            engine: EngineConfig {
                provider_instance_id: ProviderInstanceId("codex".into()),
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId("codex".into()),
                    model: "gpt-6-astra".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
            project_id: None,
        },
    )
    .unwrap();
    let thread_id = card.id.clone();

    let reply_address = ReplyAddress {
        channel_id: "C01REPLY".into(),
        thread_ts: Some("1700000100.000200".into()),
        team_id: Some("T01REPLY".into()),
        reply_broadcast: false,
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    assert!(host.send(
        &thread_id,
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::Slack {
                    connection_id: "default".into(),
                    team_id: "T01REPLY".into(),
                    channel_id: "C01REPLY".into(),
                    user_id: "U01HUMAN".into(),
                    thread_ts: Some("1700000100.000200".into()),
                    message_ts: "1700000101.000300".into(),
                    reply_address: reply_address.clone(),
                },
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "summarize deployment".into(),
                attachments: Vec::new(),
                mode: None,
                client_request_id: "slack-turn-1".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
            },
            tx,
        ),
    ));
    let _ack = rx.await.unwrap().unwrap();

    // Wait (bounded) for the fake turn to finish and enqueue the Slack outbox reply.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let entries = loop {
        let list = slack
            .manager()
            .outbox()
            .list_by_connection("default")
            .unwrap();
        if !list.is_empty() {
            break list;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for Slack outbox reply enqueue"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(entries.len(), 1);
    let reply = &entries[0];
    assert_eq!(reply.reply_address, reply_address);
    assert!(
        reply.text.contains("summarize deployment"),
        "expected assistant reply text, got {:?}",
        reply.text
    );
    assert!(
        reply
            .idempotency_key
            .starts_with(&format!("slack-reply:{}:", thread_id.as_str())),
        "expected deterministic slack-reply:<thread>:<run>:<item> key, got {}",
        reply.idempotency_key
    );

    // A normal InputSource::User turn on the same thread must NOT enqueue anything to Slack outbox!
    let (tx2, rx2) = tokio::sync::oneshot::channel();
    assert!(host.send(
        &thread_id,
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::User,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "local ui message".into(),
                attachments: Vec::new(),
                mode: None,
                client_request_id: "user-turn-2".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
            },
            tx2,
        ),
    ));
    let _ack2 = rx2.await.unwrap().unwrap();
    // Wait until the thread finishes its second run.
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(5);
    while host
        .runtime_of(&thread_id)
        .is_some_and(|rt| rt.busy || rt.active_run.is_some())
    {
        assert!(tokio::time::Instant::now() < deadline2);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let entries_after_user = slack
        .manager()
        .outbox()
        .list_by_connection("default")
        .unwrap();
    assert_eq!(
        entries_after_user.len(),
        1,
        "non-Slack user turn must not enqueue into Slack outbox"
    );

    host.shutdown().await;
}

// ============================================================================
// R1 Review Fix Verification Suite (P1-1..5, P2-6..11, P3-1..5)
// ============================================================================

mod r1_runtime_tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use goat2_contracts::{
        BotId, EngineConfig, FollowUpMode, InputSource, ModelSelection, ProviderCapabilities,
        ProviderInstanceId, ReplyAddress, RuntimeMode, SlackAuthMode, SlackBotBinding,
        SlackChannelScope, SlackConnectionStatus, SlackOutboxStatus, ThreadId, ThreadKind,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use crate::channels::slack::lease::{
        LeaseError, OpenRaftControlLeaseBackend, SlackLeaseBackend,
    };
    use crate::channels::slack::runtime::{SlackRuntime, SlackRuntimeOptions, now_ms};
    use crate::channels::slack::sidecar::{
        SlackSidecarEvent, SlackSidecarFactory, SlackSidecarInbound, SlackSidecarPingResult,
        SlackSidecarSendError, SlackSidecarSession, SlackSidecarStartParams,
        SlackSidecarStartResult, parse_sidecar_event,
    };
    use crate::channels::slack::{
        SlackConfigureRequest, SlackCredentialsUpdate, SlackDeliveryResult, SlackInboundEvent,
        SlackIngestOutcome, SlackLeaseRenewOutcome,
    };
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    use crate::core::actor::{Msg, NewInput};
    use crate::core::commands::{NewThread, create_thread};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::engine::{
        EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
        RequestAnswer, SessionSpec, SteerResult, TurnOutcome, TurnSettings, TurnStartResult,
    };
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    use super::{T0, fake_token};

    async fn wait_until<F>(timeout: Duration, mut pred: F)
    where
        F: FnMut() -> bool,
    {
        let deadline = tokio::time::Instant::now() + timeout;
        while !pred() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for test condition"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    type SendHandler = Arc<
        dyn Fn(u64, &ReplyAddress, &str) -> Result<SlackDeliveryResult, SlackSidecarSendError>
            + Send
            + Sync,
    >;

    struct MockSidecarSession {
        id: usize,
        connected_on_start: bool,
        start_delay: Duration,
        events_tx: Mutex<Option<mpsc::UnboundedSender<SlackSidecarEvent>>>,
        started_params: Arc<Mutex<Vec<SlackSidecarStartParams>>>,
        tracked_threads: Arc<Mutex<Vec<(String, String)>>>,
        sent_messages: Arc<Mutex<Vec<(u64, ReplyAddress, String)>>>,
        send_handler: Mutex<SendHandler>,
        live_count: Arc<AtomicUsize>,
        stopped: AtomicBool,
    }

    impl MockSidecarSession {
        fn emit(&self, event: SlackSidecarEvent) {
            if let Some(tx) = self
                .events_tx
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
            {
                let _ = tx.send(event);
            }
        }

        fn crash_channel(&self) {
            self.events_tx
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
        }

        fn is_stopped(&self) -> bool {
            self.stopped.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl SlackSidecarSession for MockSidecarSession {
        async fn start(
            &self,
            params: SlackSidecarStartParams,
        ) -> Result<SlackSidecarStartResult, String> {
            if !self.start_delay.is_zero() {
                tokio::time::sleep(self.start_delay).await;
            }
            self.started_params
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(params.clone());
            Ok(SlackSidecarStartResult {
                team_id: params.team_id.or_else(|| Some("T01MOCK".into())),
                bot_user_id: params.bot_user_id.or_else(|| Some("U01BOTMOCK".into())),
                team_name: Some("Mock Workspace".into()),
                connected: self.connected_on_start,
            })
        }

        async fn renew_lease(
            &self,
            _connection_id: &str,
            _lease_seq: u64,
            _expires_at_ms: Option<u64>,
        ) -> Result<bool, String> {
            Ok(true)
        }

        async fn send(
            &self,
            lease_seq: u64,
            reply_address: &ReplyAddress,
            text: &str,
        ) -> Result<SlackDeliveryResult, SlackSidecarSendError> {
            self.sent_messages
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((lease_seq, reply_address.clone(), text.to_owned()));
            let handler = Arc::clone(&self.send_handler.lock().unwrap_or_else(|p| p.into_inner()));
            handler(lease_seq, reply_address, text)
        }

        async fn ping(&self, _bot_token: Option<&str>) -> Result<SlackSidecarPingResult, String> {
            Ok(SlackSidecarPingResult {
                ok: true,
                ready: self.connected_on_start,
                latency_ms: 1,
                team_id: Some("T01MOCK".into()),
                team_name: Some("Mock Workspace".into()),
                bot_user_id: Some("U01BOTMOCK".into()),
                message: "ready".into(),
            })
        }

        async fn track_thread(&self, channel_id: &str, thread_ts: &str) -> Result<(), String> {
            self.tracked_threads
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((channel_id.to_owned(), thread_ts.to_owned()));
            Ok(())
        }

        async fn stop(&self, _reason: &str) -> Result<(), String> {
            if !self.stopped.swap(true, Ordering::SeqCst) {
                self.live_count.fetch_sub(1, Ordering::SeqCst);
            }
            self.events_tx
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            let _ = self.id;
            Ok(())
        }
    }

    struct MockSidecarFactory {
        connected_on_start: bool,
        start_delay: Duration,
        sessions: Mutex<Vec<Arc<MockSidecarSession>>>,
        started_params: Arc<Mutex<Vec<SlackSidecarStartParams>>>,
        tracked_threads: Arc<Mutex<Vec<(String, String)>>>,
        sent_messages: Arc<Mutex<Vec<(u64, ReplyAddress, String)>>>,
        send_handler: Mutex<SendHandler>,
        live_count: Arc<AtomicUsize>,
        spawn_count: AtomicUsize,
    }

    impl MockSidecarFactory {
        fn new(connected_on_start: bool) -> Arc<Self> {
            let default_handler: SendHandler = Arc::new(|_, _, _| {
                Ok(SlackDeliveryResult::Delivered {
                    slack_message_ts: "1700009999.000100".into(),
                })
            });
            Arc::new(Self {
                connected_on_start,
                start_delay: Duration::ZERO,
                sessions: Mutex::new(Vec::new()),
                started_params: Arc::new(Mutex::new(Vec::new())),
                tracked_threads: Arc::new(Mutex::new(Vec::new())),
                sent_messages: Arc::new(Mutex::new(Vec::new())),
                send_handler: Mutex::new(default_handler),
                live_count: Arc::new(AtomicUsize::new(0)),
                spawn_count: AtomicUsize::new(0),
            })
        }

        fn with_start_delay(connected_on_start: bool, start_delay: Duration) -> Arc<Self> {
            let default_handler: SendHandler = Arc::new(|_, _, _| {
                Ok(SlackDeliveryResult::Delivered {
                    slack_message_ts: "1700009999.000100".into(),
                })
            });
            Arc::new(Self {
                connected_on_start,
                start_delay,
                sessions: Mutex::new(Vec::new()),
                started_params: Arc::new(Mutex::new(Vec::new())),
                tracked_threads: Arc::new(Mutex::new(Vec::new())),
                sent_messages: Arc::new(Mutex::new(Vec::new())),
                send_handler: Mutex::new(default_handler),
                live_count: Arc::new(AtomicUsize::new(0)),
                spawn_count: AtomicUsize::new(0),
            })
        }

        fn set_send_handler(&self, handler: SendHandler) {
            *self.send_handler.lock().unwrap_or_else(|p| p.into_inner()) = handler;
        }

        fn spawn_count(&self) -> usize {
            self.spawn_count.load(Ordering::SeqCst)
        }

        fn live_count(&self) -> usize {
            self.live_count.load(Ordering::SeqCst)
        }

        fn session(&self, index: usize) -> Option<Arc<MockSidecarSession>> {
            self.sessions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(index)
                .cloned()
        }

        fn latest_session(&self) -> Option<Arc<MockSidecarSession>> {
            self.sessions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .last()
                .cloned()
        }
    }

    impl SlackSidecarFactory for MockSidecarFactory {
        fn spawn(
            &self,
            events_tx: mpsc::UnboundedSender<SlackSidecarEvent>,
        ) -> Result<Arc<dyn SlackSidecarSession>, String> {
            let id = self.spawn_count.fetch_add(1, Ordering::SeqCst) + 1;
            self.live_count.fetch_add(1, Ordering::SeqCst);
            let handler = Arc::clone(&self.send_handler.lock().unwrap_or_else(|p| p.into_inner()));
            let session = Arc::new(MockSidecarSession {
                id,
                connected_on_start: self.connected_on_start,
                start_delay: self.start_delay,
                events_tx: Mutex::new(Some(events_tx)),
                started_params: Arc::clone(&self.started_params),
                tracked_threads: Arc::clone(&self.tracked_threads),
                sent_messages: Arc::clone(&self.sent_messages),
                send_handler: Mutex::new(handler),
                live_count: Arc::clone(&self.live_count),
                stopped: AtomicBool::new(false),
            });
            self.sessions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(Arc::clone(&session));
            Ok(session)
        }
    }

    type RecordedModes = Arc<Mutex<Vec<(ThreadId, RuntimeMode, Vec<String>)>>>;
    type RecordedSteers = Arc<Mutex<Vec<(ThreadId, Vec<String>)>>>;

    struct ModeRecordingSession {
        thread_id: ThreadId,
        inner: Box<dyn EngineSession>,
        recorded_modes: RecordedModes,
        recorded_steers: RecordedSteers,
        decline_steers: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl EngineSession for ModeRecordingSession {
        async fn start_turn(
            &self,
            inputs: Vec<EngineInput>,
            settings: &TurnSettings,
        ) -> TurnStartResult {
            let texts: Vec<String> = inputs.iter().map(|i| i.text.clone()).collect();
            self.recorded_modes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((self.thread_id.clone(), settings.runtime_mode.clone(), texts));
            self.inner.start_turn(inputs, settings).await
        }

        async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
            let texts: Vec<String> = inputs.iter().map(|i| i.text.clone()).collect();
            self.recorded_steers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((self.thread_id.clone(), texts));
            if self
                .decline_steers
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return SteerResult::Declined {
                    reason: "test steer declined".into(),
                };
            }
            self.inner.steer(turn_id, inputs).await
        }

        async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
            self.inner.interrupt(turn_id).await
        }

        async fn answer_request(
            &self,
            key: &str,
            answer: RequestAnswer,
        ) -> Result<(), EngineError> {
            self.inner.answer_request(key, answer).await
        }

        fn reports_turn_started(&self) -> bool {
            self.inner.reports_turn_started()
        }

        async fn shutdown(&self) {
            self.inner.shutdown().await;
        }
    }

    struct ModeRecordingEngineFactory {
        inner: Arc<FakeEngine>,
        recorded_modes: RecordedModes,
        recorded_steers: RecordedSteers,
        decline_steers: Arc<std::sync::atomic::AtomicBool>,
    }

    impl ModeRecordingEngineFactory {
        fn new(inner: Arc<FakeEngine>) -> Arc<Self> {
            Arc::new(Self {
                inner,
                recorded_modes: Arc::new(Mutex::new(Vec::new())),
                recorded_steers: Arc::new(Mutex::new(Vec::new())),
                decline_steers: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            })
        }
    }

    #[async_trait]
    impl EngineFactory for ModeRecordingEngineFactory {
        async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
            let thread_id = spec.thread_id.clone();
            let handle = self.inner.start(spec).await?;
            Ok(EngineHandle {
                engine_ref: handle.engine_ref,
                session: Box::new(ModeRecordingSession {
                    thread_id,
                    inner: handle.session,
                    recorded_modes: Arc::clone(&self.recorded_modes),
                    recorded_steers: Arc::clone(&self.recorded_steers),
                    decline_steers: Arc::clone(&self.decline_steers),
                }),
                events: handle.events,
            })
        }

        fn capabilities(&self) -> ProviderCapabilities {
            self.inner.capabilities()
        }
    }

    fn open_test_host(dir: &std::path::Path, engine: Arc<dyn EngineFactory>) -> Host {
        let (lane_store, _) = LaneAStore::open_unsynced(dir).unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
        let opts = HostOptions::new(
            dir.to_path_buf(),
            1,
            "test-token".into(),
            dir.display().to_string(),
        );
        let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
        factories.insert("codex".into(), engine);
        Host::open_with_factories(opts, store, factories, StallRecorder::open(dir).unwrap())
            .unwrap()
    }

    fn fast_options() -> SlackRuntimeOptions {
        SlackRuntimeOptions {
            backoff_base: Duration::from_millis(15),
            backoff_max: Duration::from_millis(60),
            outbox_poll_interval: Duration::from_millis(20),
        }
    }

    fn ready_save_req(connection_id: &str, auth_mode: SlackAuthMode) -> SlackConfigureRequest {
        SlackConfigureRequest {
            connection_id: connection_id.into(),
            enabled: true,
            credentials: Some(SlackCredentialsUpdate {
                app_token: Some(fake_token("xapp", "1-A123-456-testapp")),
                bot_token: Some(fake_token("xoxb", "123-456-testbot")),
                signing_secret: Some("signsec-r1-test".into()),
                clear_credentials: false,
            }),
            team_id: Some("T01MOCK".into()),
            bot_user_id: Some("U01BOTMOCK".into()),
            auth_mode: Some(auth_mode),
            unlinked_runtime_mode_ceiling: Some(RuntimeMode::ApprovalRequired),
            channel_scope: Some(SlackChannelScope::All),
            allowed_channel_ids: Some(Vec::new()),
            bot_bindings: Some(Vec::new()),
        }
    }

    // 1. Boot auto-resume + idle unconfigured host + dynamic machine_id (R1-P1-1, P3-3)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_boot_idle_when_unconfigured_and_auto_resumes_enabled_on_restart() {
        let dir = TempDir::new().unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));

        // Fresh unconfigured host: Host::start + spawn_slack_resume_if_configured MUST stay
        // completely idle (no SlackRuntime init, no SQLite).
        let host1 = open_test_host(dir.path(), fake.clone());
        host1.start(&[]).await.unwrap();
        host1.spawn_slack_resume_if_configured();
        assert!(
            !host1.has_slack_runtime(),
            "unconfigured host must not init SlackRuntime"
        );
        assert!(
            !dir.path().join("slack").join("state.sqlite").exists(),
            "unconfigured host must not create slack/state.sqlite"
        );

        // Verify dynamic machine_id updates after set_machine before fleet_work initializes machine (P3-3).
        let mid_dir = TempDir::new().unwrap();
        let host_mid = open_test_host(mid_dir.path(), fake.clone());
        let rt_mid = host_mid.slack_runtime();
        assert!(rt_mid.machine_id().starts_with("host-"));
        host_mid.set_machine(
            serde_json::from_value(json!({ "nodeId": "mac-dynamic-42", "name": "Dev Mac" }))
                .unwrap(),
        );
        assert_eq!(rt_mid.machine_id(), "mac-dynamic-42");
        host_mid.shutdown().await;
        drop(host_mid);

        // Configure an enabled Slack connection on host1.
        let rt1 = host1.slack_runtime();

        let factory1 = MockSidecarFactory::new(true);
        rt1.set_sidecar_factory(Some(factory1.clone()));
        let saved = rt1
            .save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();
        assert_eq!(saved.status, SlackConnectionStatus::Connected);
        assert_eq!(factory1.spawn_count(), 1);
        host1.shutdown().await;
        drop(host1);

        // Restart host against the same data dir following server.rs boot sequence:
        // 1. Host::start() does NOT synchronously block on Slack startup
        // 2. control_plane.set(...) attaches OpenRaft BEFORE Slack acquires its first lease
        // 3. spawn_slack_resume_if_configured() returns immediately (non-blocking) and resumes!
        let host2 = open_test_host(dir.path(), fake);
        host2.start(&[]).await.unwrap();
        assert!(
            !host2.has_slack_runtime(),
            "Host::start must not synchronously init Slack before control_plane.set"
        );
        let cp2 = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "mac-dynamic-42".into(),
        ))
        .await
        .unwrap();
        let _ = host2.inner.control_plane.set(cp2);

        let factory2 = MockSidecarFactory::with_start_delay(true, Duration::from_millis(80));
        host2
            .slack_runtime()
            .set_sidecar_factory(Some(factory2.clone()));

        let resume_call_started = std::time::Instant::now();
        host2.spawn_slack_resume_if_configured();
        assert!(
            resume_call_started.elapsed() < Duration::from_millis(50),
            "spawn_slack_resume_if_configured must return immediately without blocking server boot"
        );

        wait_until(Duration::from_secs(3), || {
            factory2.spawn_count() == 1
                && host2
                    .slack_runtime()
                    .manager()
                    .get_connection("default", now_ms())
                    .ok()
                    .flatten()
                    .is_some_and(|c| c.status == SlackConnectionStatus::Connected)
        })
        .await;
        assert!(
            host2.slack_runtime().lease_backend().is_raft_active(),
            "OpenRaft control plane must be active when Slack resumes"
        );
        let resumed = host2
            .slack_runtime()
            .manager()
            .get_connection("default", now_ms())
            .unwrap()
            .unwrap();
        assert_eq!(resumed.status, SlackConnectionStatus::Connected);
        assert!(resumed.lease.as_ref().is_some_and(|l| l.active));
        host2.shutdown().await;
    }

    // 2. Supervisor crash / lease-loss recovery & permanent stop on Revoked (R1-P1-1)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_supervisor_recovers_from_crash_and_lease_loss_and_stops_on_revoked() {
        let dir = TempDir::new().unwrap();
        let cp = ControlPlaneHandle::disabled();
        let backend = Arc::new(OpenRaftControlLeaseBackend::new(cp));
        let rt = SlackRuntime::open(dir.path(), "mac-recover", backend);
        rt.set_options(fast_options());

        let factory = MockSidecarFactory::new(true);
        rt.set_sidecar_factory(Some(factory.clone()));

        let saved = rt
            .save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();
        assert_eq!(saved.status, SlackConnectionStatus::Connected);
        assert_eq!(factory.spawn_count(), 1);

        // Simulate sidecar crash (events channel closes unexpectedly) -> must recover and spawn session #2!
        let s1 = factory.session(0).unwrap();
        s1.crash_channel();
        wait_until(Duration::from_secs(3), || {
            factory.spawn_count() >= 2 && s1.is_stopped()
        })
        .await;
        assert_eq!(factory.live_count(), 1);

        // Simulate LeaseLost event on session #2 -> must recover and spawn session #3!
        let s2 = factory.session(1).unwrap();
        s2.emit(SlackSidecarEvent::LeaseLost {
            lease_seq: 1,
            reason: "lease_expired".into(),
        });
        wait_until(Duration::from_secs(3), || {
            factory.spawn_count() >= 3 && s2.is_stopped()
        })
        .await;
        assert_eq!(factory.live_count(), 1);

        // Simulate Revoked event on session #3 -> must transition to Error and STOP retrying!
        let s3 = factory.session(2).unwrap();
        s3.emit(SlackSidecarEvent::Revoked {
            kind: "tokens_revoked".into(),
        });
        wait_until(Duration::from_secs(3), || {
            rt.active_connection_count() == 0 && s3.is_stopped()
        })
        .await;
        let after_revoke = rt
            .manager()
            .get_connection("default", now_ms())
            .unwrap()
            .unwrap();
        assert_eq!(after_revoke.status, SlackConnectionStatus::Error);
        assert!(
            after_revoke
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("revoked"))
        );
        // Confirm no extra spawns happen after permanent revocation.
        let count_after_revoke = factory.spawn_count();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(factory.spawn_count(), count_after_revoke);
        rt.shutdown().await;
    }

    // 3. Send transport error / RPC timeout -> non-retryable Ambiguous dead_letter (R1-P1-2)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_send_transport_error_becomes_ambiguous_dead_letter_never_retried() {
        let dir = TempDir::new().unwrap();
        let backend = Arc::new(OpenRaftControlLeaseBackend::new(
            ControlPlaneHandle::disabled(),
        ));
        let rt = SlackRuntime::open(dir.path(), "mac-ambig", backend);
        rt.set_options(fast_options());

        let factory = MockSidecarFactory::new(true);
        let send_calls = Arc::new(AtomicUsize::new(0));
        let send_calls_clone = Arc::clone(&send_calls);
        factory.set_send_handler(Arc::new(move |_, _, _| {
            send_calls_clone.fetch_add(1, Ordering::SeqCst);
            Err(SlackSidecarSendError::PostDispatch(
                "Slack sidecar RPC slack.send timed out".into(),
            ))
        }));
        rt.set_sidecar_factory(Some(factory.clone()));

        rt.save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();

        rt.on_turn_completed(
            &ThreadId::from("thr-ambig"),
            &goat2_contracts::RunId::new("run-ambig"),
            None,
            "default",
            ReplyAddress {
                channel_id: "C01AMBIG".into(),
                thread_ts: Some("1700000100.000100".into()),
                team_id: Some("T01MOCK".into()),
                reply_broadcast: false,
            },
            "Do not duplicate me",
        )
        .await;

        wait_until(Duration::from_secs(3), || {
            rt.manager()
                .outbox()
                .list_by_connection("default")
                .unwrap()
                .first()
                .is_some_and(|e| e.status == SlackOutboxStatus::DeadLetter)
        })
        .await;

        // Wait multiple outbox poll intervals to prove it is NEVER retried!
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(send_calls.load(Ordering::SeqCst), 1);
        let entries = rt.manager().outbox().list_by_connection("default").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, SlackOutboxStatus::DeadLetter);
        assert!(
            entries[0]
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("ambiguous_transport"))
        );
        rt.shutdown().await;
    }

    // 4. Top-level channel @mention replies in-thread; top-level DM stays unthreaded (R1-P1-3)
    #[test]
    fn slack_top_level_channel_mention_replies_in_thread_while_dm_stays_unthreaded() {
        let (_dir, mgr) = super::new_test_manager();
        super::configure_ready_connection(&mgr, "slack-thread", Some(SlackAuthMode::Workspace));
        let started = mgr.start_connection("slack-thread", "mac-1", T0).unwrap();
        let seq = started.lease.unwrap().lease_seq;

        // Top-level channel @mention (`is_direct_message = false`, `thread_ts = None`) -> MUST reply in-thread!
        let mention_out = mgr
            .ingest_event(
                SlackInboundEvent {
                    connection_id: "slack-thread".into(),
                    holder_machine_id: "mac-1".into(),
                    lease_seq: seq,
                    event_id: Some("EvMentionTop".into()),
                    client_msg_id: None,
                    team_id: "T01234567".into(),
                    channel_id: "C01234567".into(),
                    is_direct_message: false,
                    user_id: "U_ALICE".into(),
                    thread_ts: None,
                    message_ts: "1700001111.000200".into(),
                    reply_broadcast: false,
                    text: "hello channel".into(),
                    requested_runtime_mode: None,
                    from_me: false,
                    is_bot_message: false,
                },
                T0 + 10,
            )
            .unwrap();
        match mention_out {
            SlackIngestOutcome::Accepted(accepted) => match accepted.input_source {
                InputSource::Slack { reply_address, .. } => {
                    assert_eq!(
                        reply_address.thread_ts.as_deref(),
                        Some("1700001111.000200"),
                        "top-level channel @mention must reply in-thread under message_ts"
                    );
                }
                other => panic!("expected Slack input source, got {other:?}"),
            },
            other => panic!("expected Accepted, got {other:?}"),
        }

        // Top-level DM (`is_direct_message = true`, `thread_ts = None`) -> stays unthreaded (`None`)!
        let dm_out = mgr
            .ingest_event(
                SlackInboundEvent {
                    connection_id: "slack-thread".into(),
                    holder_machine_id: "mac-1".into(),
                    lease_seq: seq,
                    event_id: Some("EvDmTop".into()),
                    client_msg_id: None,
                    team_id: "T01234567".into(),
                    channel_id: "D0999888777".into(),
                    is_direct_message: true,
                    user_id: "U_ALICE".into(),
                    thread_ts: None,
                    message_ts: "1700002222.000300".into(),
                    reply_broadcast: false,
                    text: "hello dm".into(),
                    requested_runtime_mode: None,
                    from_me: false,
                    is_bot_message: false,
                },
                T0 + 20,
            )
            .unwrap();
        match dm_out {
            SlackIngestOutcome::Accepted(accepted) => match accepted.input_source {
                InputSource::Slack { reply_address, .. } => {
                    assert_eq!(reply_address.thread_ts, None);
                }
                other => panic!("expected Slack input source, got {other:?}"),
            },
            other => panic!("expected Accepted, got {other:?}"),
        }
    }

    // 5. CRITICAL SECURITY (R1-P1-4): Enforce per-user ceiling on existing FullAccess threads,
    //    FullAccess bound bot threads, AND block steering lower-privilege inputs into higher-privilege turns!
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_security_ceiling_clamps_existing_thread_bound_bot_and_blocks_privileged_steer() {
        let dir = TempDir::new().unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript {
            turn_ms: 15,
            ..FakeScript::default()
        }));
        let recorder = ModeRecordingEngineFactory::new(fake.clone());
        let host = open_test_host(dir.path(), recorder.clone());
        host.start(&[]).await.unwrap();

        let slack = host.slack_runtime();
        let factory = MockSidecarFactory::new(true);
        slack.set_sidecar_factory(Some(factory.clone()));

        // Create a high-privilege (FullAccess) bound bot thread for channel C_BOTCHAN.
        let bot_id = BotId::from("bot-highpriv");
        let bot_card = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Bot,
                title: "High-Priv Ops Bot".into(),
                bot_id: Some(bot_id.clone()),
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();

        let mut req = ready_save_req("default", SlackAuthMode::Workspace);
        req.bot_bindings = Some(vec![SlackBotBinding {
            channel_id: "C_BOTCHAN".into(),
            bot_id,
        }]);
        let saved = slack.save_settings(req).await.unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;

        // Link an admin user with FullAccess ceiling.
        let code = slack
            .manager()
            .issue_link_code_with_ceiling(
                "default",
                "admin-owner",
                RuntimeMode::FullAccess,
                RuntimeMode::FullAccess,
                now_ms(),
                60_000,
            )
            .unwrap();
        slack
            .manager()
            .auth()
            .redeem_link_code("default", "T01MOCK", "U_ADMIN", &code.code, now_ms())
            .unwrap();

        let session = factory.session(0).unwrap();

        // Scenario A: Linked FullAccess admin creates a Slack thread (runs FullAccess), then an
        // unlinked workspace member posts into the SAME thread -> MUST run ApprovalRequired!
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvSec1".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C_SHARED".into(),
            is_direct_message: false,
            user_id: "U_ADMIN".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700005000.000100".into()),
            message_ts: "1700005000.000100".into(),
            reply_broadcast: false,
            text: "admin starts thread".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 1
        })
        .await;
        assert_eq!(
            recorder.recorded_modes.lock().unwrap()[0].1,
            RuntimeMode::FullAccess
        );
        let shared_thread_id = recorder.recorded_modes.lock().unwrap()[0].0.clone();

        // Wait for admin turn to finish before unlinked user posts.
        wait_until(Duration::from_secs(3), || {
            !host
                .runtime_of(&shared_thread_id)
                .is_some_and(|rt| rt.busy || rt.active_run.is_some())
        })
        .await;

        // Unlinked member posts in the SAME thread!
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvSec2".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C_SHARED".into(),
            is_direct_message: false,
            user_id: "U_UNLINKED".into(),
            thread_ts: Some("1700005000.000100".into()),
            reply_thread_ts: Some("1700005000.000100".into()),
            message_ts: "1700005001.000200".into(),
            reply_broadcast: false,
            text: "unlinked follow up".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: false,
        }));
        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 2
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[1].0, shared_thread_id);
            assert_eq!(
                modes[1].1,
                RuntimeMode::ApprovalRequired,
                "unlinked user on existing FullAccess thread MUST be clamped to ApprovalRequired!"
            );
        }

        // Scenario B: Unlinked user posts in channel bound to FullAccess bot -> MUST clamp to ApprovalRequired!
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvSecBot1".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C_BOTCHAN".into(),
            is_direct_message: false,
            user_id: "U_UNLINKED".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700006000.000100".into()),
            message_ts: "1700006000.000100".into(),
            reply_broadcast: false,
            text: "run deploy on ops bot".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 3
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[2].0, bot_card.id);
            assert_eq!(
                modes[2].1,
                RuntimeMode::ApprovalRequired,
                "unlinked user on FullAccess bound bot thread MUST be clamped to ApprovalRequired!"
            );
        }

        // Scenario C: Steering downgrade prevention — while a FullAccess turn is actively running
        // on a steer-mode thread, a lower-privilege Slack input MUST NOT steer into it; it must
        // queue as a follow-up and run in its own ApprovalRequired turn!
        let dir2 = TempDir::new().unwrap();
        let manual_fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let manual_rec = ModeRecordingEngineFactory::new(manual_fake.clone());
        let host2 = open_test_host(dir2.path(), manual_rec.clone());
        host2.start(&[]).await.unwrap();
        let steer_card = create_thread(
            &host2,
            None,
            NewThread {
                kind: ThreadKind::User,
                title: "Steer Security Thread".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir2.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();
        // Set thread follow_up_mode = Steer.
        host2
            .append(
                &steer_card.id,
                vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        follow_up_mode: Some(FollowUpMode::Steer),
                        ..Default::default()
                    },
                ))],
            )
            .unwrap();

        // Start a FullAccess turn by a normal user.
        let (tx1, rx1) = tokio::sync::oneshot::channel();
        host2.send(
            &steer_card.id,
            Msg::Input(
                NewInput {
                    caller_run: None,
                    from: InputSource::User,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "full access turn".into(),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: "steer-sec-1".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                },
                tx1,
            ),
        );
        let _ = rx1.await.unwrap().unwrap();
        wait_until(Duration::from_secs(3), || {
            manual_rec.recorded_modes.lock().unwrap().len() == 1
        })
        .await;
        assert_eq!(
            manual_rec.recorded_modes.lock().unwrap()[0].1,
            RuntimeMode::FullAccess
        );

        // Send a lower-privilege ApprovalRequired Slack input while FullAccess turn is running!
        let (tx2, rx2) = tokio::sync::oneshot::channel();
        host2.send(
            &steer_card.id,
            Msg::InputWithCeiling {
                input: NewInput {
                    caller_run: None,
                    from: InputSource::Slack {
                        connection_id: "default".into(),
                        team_id: "T01MOCK".into(),
                        channel_id: "C_SEC".into(),
                        user_id: "U_UNLINKED".into(),
                        thread_ts: Some("1700007000.000100".into()),
                        message_ts: "1700007001.000200".into(),
                        reply_address: ReplyAddress {
                            channel_id: "C_SEC".into(),
                            thread_ts: Some("1700007000.000100".into()),
                            team_id: Some("T01MOCK".into()),
                            reply_broadcast: false,
                        },
                    },
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "unlinked attempt to steer".into(),
                    attachments: Vec::new(),
                    mode: Some(goat2_contracts::InputMode::Steer),
                    client_request_id: "steer-sec-2".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                },
                runtime_mode_ceiling: RuntimeMode::ApprovalRequired,
                reply: tx2,
            },
        );
        let ack2 = rx2.await.unwrap().unwrap();
        assert!(
            ack2.run_id.is_none(),
            "lower-privilege input must NOT join the FullAccess running turn via steer"
        );
        assert!(
            manual_rec.recorded_steers.lock().unwrap().is_empty(),
            "engine steer() must never be called for a lower-privilege input"
        );

        // Finish turn 1 -> turn 2 starts cleanly with ApprovalRequired!
        let first_turn_id = manual_fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn { turn_id, .. } => Some(turn_id),
                _ => None,
            })
            .unwrap();
        manual_fake.emit(
            &steer_card.id,
            EngineEvent::TurnFinished {
                turn_id: first_turn_id,
                outcome: TurnOutcome::Done,
            },
        );
        wait_until(Duration::from_secs(3), || {
            manual_rec.recorded_modes.lock().unwrap().len() == 2
        })
        .await;
        assert_eq!(
            manual_rec.recorded_modes.lock().unwrap()[1].1,
            RuntimeMode::ApprovalRequired
        );

        host2.shutdown().await;
        host.shutdown().await;
    }

    // 6. Concurrent save_settings / reconnect serialized with zero orphan sidecars (R1-P2-6)
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn slack_concurrent_save_and_reconnect_serialized_zero_orphan_sidecars() {
        let dir = TempDir::new().unwrap();
        let backend = Arc::new(OpenRaftControlLeaseBackend::new(
            ControlPlaneHandle::disabled(),
        ));
        let rt = SlackRuntime::open(dir.path(), "mac-conc", backend);
        let factory = MockSidecarFactory::with_start_delay(true, Duration::from_millis(25));
        rt.set_sidecar_factory(Some(factory.clone()));

        rt.save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();

        let mut joins = Vec::new();
        for idx in 0..6 {
            let rt_clone = Arc::clone(&rt);
            joins.push(tokio::spawn(async move {
                if idx % 2 == 0 {
                    let _ = rt_clone
                        .save_settings(ready_save_req("default", SlackAuthMode::Linked))
                        .await;
                } else {
                    let _ = rt_clone.reconnect("default").await;
                }
            }));
        }
        for j in joins {
            j.await.unwrap();
        }

        assert_eq!(
            factory.live_count(),
            1,
            "expected exactly 1 live sidecar after concurrent saves/reconnects (zero orphans)"
        );
        assert_eq!(rt.active_connection_count(), 1);
        rt.shutdown().await;
        assert_eq!(factory.live_count(), 0);
    }

    // 7. Honest status: no helper -> NOT Connected; lease renewal preserves helper status (R1-P2-7)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_honest_status_never_connected_without_helper_and_renewal_preserves_helper_status()
     {
        let dir = TempDir::new().unwrap();
        let backend = Arc::new(OpenRaftControlLeaseBackend::new(
            ControlPlaneHandle::disabled(),
        ));
        let rt = SlackRuntime::open(dir.path(), "mac-honest", backend);
        rt.set_sidecar_factory(None);

        let saved = rt
            .save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();
        assert_eq!(saved.status, SlackConnectionStatus::Connecting);
        let ping = rt.test_ping("default").await.unwrap();
        assert!(
            !ping.ready,
            "test_ping must not report ready without live helper"
        );
        assert!(!ping.ok);

        // Lease renewal MUST NOT overwrite helper-reported Reconnecting / Error status!
        let seq = saved.lease.unwrap().lease_seq;
        rt.manager()
            .mark_status(
                "default",
                SlackConnectionStatus::Reconnecting,
                Some("socket drop"),
            )
            .unwrap();
        let renewed = rt
            .manager()
            .renew_lease("default", "mac-honest", seq, now_ms())
            .unwrap();
        assert!(matches!(renewed, SlackLeaseRenewOutcome::Renewed(_)));
        let after_renew = rt
            .manager()
            .get_connection("default", now_ms())
            .unwrap()
            .unwrap();
        assert_eq!(
            after_renew.status,
            SlackConnectionStatus::Reconnecting,
            "renew_lease must preserve helper-reported Reconnecting status"
        );
        rt.shutdown().await;
    }

    // 8. Outbox durability: enqueue without lease + 1-by-1 claim prevents unsent dead_letter (R1-P2-8)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_outbox_enqueues_without_lease_and_claims_one_by_one_preserving_unsent_rows() {
        let dir = TempDir::new().unwrap();
        let backend = Arc::new(OpenRaftControlLeaseBackend::new(
            ControlPlaneHandle::disabled(),
        ));
        let rt = SlackRuntime::open(dir.path(), "mac-outbox", backend);
        rt.set_options(fast_options());

        // Configure connection WITHOUT starting (no active lease!).
        let mut req = ready_save_req("default", SlackAuthMode::Linked);
        req.enabled = false;
        rt.save_settings(req).await.unwrap();

        // Enqueue 2 replies during the lease gap -> MUST persist as Pending (never dropped!).
        for idx in 1..=2 {
            rt.on_turn_completed(
                &ThreadId::from("thr-gap"),
                &goat2_contracts::RunId::new(format!("run-gap-{idx}")),
                None,
                "default",
                ReplyAddress {
                    channel_id: "C01GAP".into(),
                    thread_ts: Some("1700008000.000100".into()),
                    team_id: Some("T01MOCK".into()),
                    reply_broadcast: false,
                },
                &format!("Reply {idx}"),
            )
            .await;
        }
        let queued = rt.manager().outbox().list_by_connection("default").unwrap();
        assert_eq!(queued.len(), 2);
        assert!(
            queued
                .iter()
                .all(|e| e.status == SlackOutboxStatus::Pending)
        );

        // Now install a mock sidecar whose 1st send releases the lease mid-loop!
        // Because flush_connection_outbox claims 1-by-1, entry #2 MUST stay Pending (NOT in_flight / dead_letter)!
        let factory = MockSidecarFactory::new(true);
        let mgr_for_cb = Arc::clone(rt.manager());
        let first_done = Arc::new(AtomicBool::new(false));
        let first_done_cb = Arc::clone(&first_done);
        factory.set_send_handler(Arc::new(move |lease_seq, _, _| {
            if !first_done_cb.swap(true, Ordering::SeqCst) {
                let _ = mgr_for_cb
                    .leases()
                    .release("default", "mac-outbox", lease_seq, now_ms());
            }
            Ok(SlackDeliveryResult::Delivered {
                slack_message_ts: format!("1700008100.{lease_seq:06}"),
            })
        }));
        rt.set_sidecar_factory(Some(factory.clone()));

        // Re-enable connection -> flushes entry #1, hits fence break before claiming entry #2,
        // then recovery reacquires lease and delivers entry #2 without dead-lettering it!
        rt.save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();

        wait_until(Duration::from_secs(3), || {
            rt.manager()
                .outbox()
                .list_by_connection("default")
                .unwrap()
                .iter()
                .all(|e| e.status == SlackOutboxStatus::Delivered)
        })
        .await;

        let final_rows = rt.manager().outbox().list_by_connection("default").unwrap();
        assert_eq!(final_rows.len(), 2);
        assert!(
            final_rows
                .iter()
                .all(|e| e.status == SlackOutboxStatus::Delivered)
        );
        rt.shutdown().await;
    }

    // 9. Persisted conversation-to-thread map + trackedThreadKeys + track_thread + denied unlinked
    //    reply + failed Slack run status reply (R1-P2-9, R1-P2-10)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_persisted_conversation_map_tracked_threads_denied_unlinked_reply_and_failed_run_reply()
     {
        let dir = TempDir::new().unwrap();
        let fake1 = Arc::new(FakeEngine::new(FakeScript {
            turn_ms: 10,
            ..FakeScript::default()
        }));
        let host1 = open_test_host(dir.path(), fake1.clone());
        host1.start(&[]).await.unwrap();

        let factory1 = MockSidecarFactory::new(true);
        host1
            .slack_runtime()
            .set_sidecar_factory(Some(factory1.clone()));
        host1.slack_runtime().set_options(fast_options());

        let saved = host1
            .slack_runtime()
            .save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;

        let session1 = factory1.session(0).unwrap();

        // A. Unlinked user in Linked mode -> denied AND receives deduplicated link-instructions reply!
        session1.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvDeniedUnlinked".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C01TEAM".into(),
            is_direct_message: false,
            user_id: "U_STRANGER".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700009000.000100".into()),
            message_ts: "1700009000.000100".into(),
            reply_broadcast: false,
            text: "hi".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            !factory1.sent_messages.lock().unwrap().is_empty()
        })
        .await;
        {
            let sent = factory1.sent_messages.lock().unwrap();
            assert!(
                sent[0].2.contains("Settings") && sent[0].2.contains("link <CODE>"),
                "expected link instructions reply, got {:?}",
                sent[0].2
            );
            assert_eq!(sent[0].1.thread_ts.as_deref(), Some("1700009000.000100"));
        }

        // B. Link user -> send channel @mention -> creates thread, persists mapping, calls track_thread!
        let code = host1
            .slack_runtime()
            .manager()
            .issue_link_code("default", "owner-1", now_ms(), 60_000)
            .unwrap();
        host1
            .slack_runtime()
            .manager()
            .auth()
            .redeem_link_code("default", "T01MOCK", "U_LINKED1", &code.code, now_ms())
            .unwrap();

        session1.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvConv1".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C01TEAM".into(),
            is_direct_message: false,
            user_id: "U_LINKED1".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700009100.000100".into()),
            message_ts: "1700009100.000100".into(),
            reply_broadcast: false,
            text: "start conversation".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            !factory1.tracked_threads.lock().unwrap().is_empty()
                && factory1.sent_messages.lock().unwrap().len() >= 2
        })
        .await;
        assert_eq!(
            factory1.tracked_threads.lock().unwrap()[0],
            ("C01TEAM".to_owned(), "1700009100.000100".to_owned())
        );
        let mapped_thread_1 = host1
            .slack_runtime()
            .manager()
            .get_conversation_thread("default", "C01TEAM", "1700009100.000100")
            .unwrap()
            .expect("conversation thread persisted in SQLite");
        host1.shutdown().await;
        drop(host1);

        // C. Restart host: verify trackedThreadKeys sent in slack.start AND follow-up maps to SAME thread!
        //    Also use auto_finish: false and emit TurnFinished(Failed) with no assistant text ->
        //    verify Slack receives a concise failure reply!
        let fake2 = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let host2 = open_test_host(dir.path(), fake2.clone());
        let factory2 = MockSidecarFactory::new(true);
        host2
            .slack_runtime()
            .set_sidecar_factory(Some(factory2.clone()));
        host2.slack_runtime().set_options(fast_options());
        host2.start(&[]).await.unwrap();
        host2.spawn_slack_resume_if_configured();

        wait_until(Duration::from_secs(3), || {
            !factory2.started_params.lock().unwrap().is_empty()
        })
        .await;
        {
            let params = factory2.started_params.lock().unwrap();
            assert!(
                params[0]
                    .tracked_thread_keys
                    .contains(&"C01TEAM:1700009100.000100".to_owned()),
                "persisted trackedThreadKeys must be passed on slack.start: {:?}",
                params[0].tracked_thread_keys
            );
        }

        let seq2 = host2
            .slack_runtime()
            .manager()
            .get_connection("default", now_ms())
            .unwrap()
            .unwrap()
            .lease
            .unwrap()
            .lease_seq;
        let session2 = factory2.latest_session().unwrap();
        session2.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq: seq2,
            event_id: Some("EvConv2AfterRestart".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C01TEAM".into(),
            is_direct_message: false,
            user_id: "U_LINKED1".into(),
            thread_ts: Some("1700009100.000100".into()),
            reply_thread_ts: Some("1700009100.000100".into()),
            message_ts: "1700009200.000200".into(),
            reply_broadcast: false,
            text: "follow up after restart".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: false,
        }));
        wait_until(Duration::from_secs(3), || {
            fake2.calls().iter().any(|c| {
                matches!(
                    c,
                    crate::engine::fake::FakeCall::Turn { thread_id, .. }
                        if thread_id.as_str() == mapped_thread_1
                )
            })
        })
        .await;

        let turn_id = fake2
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn { turn_id, .. } => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake2.emit(
            &ThreadId::from(mapped_thread_1.as_str()),
            EngineEvent::TurnFinished {
                turn_id,
                outcome: TurnOutcome::Failed {
                    reason: "provider crashed".into(),
                },
            },
        );
        wait_until(Duration::from_secs(3), || {
            factory2
                .sent_messages
                .lock()
                .unwrap()
                .iter()
                .any(|(_, _, text)| text.contains("failed before producing a reply"))
        })
        .await;

        host2.shutdown().await;
    }

    // 10. parse_sidecar_event unit tests + CurrentThread OpenRaft fail-fast (P3-1, P3-2, R1-P2-11)
    #[test]
    fn slack_parse_sidecar_event_all_variants() {
        // inbound with replyAddress.threadTs, fromMe, isBotMessage
        let inbound = parse_sidecar_event(&json!({
            "type": "inbound",
            "envelope": {
                "connectionId": "default",
                "leaseSeq": 7,
                "isDirectMessage": false,
                "fromMe": true,
                "isBotMessage": true,
                "text": "hello world",
                "replyAddress": {
                    "channelId": "C01",
                    "threadTs": "1700000001.000100",
                    "replyBroadcast": true
                },
                "dedup": {
                    "eventId": "Ev123",
                    "clientMsgId": "cm-1",
                    "teamId": "T01",
                    "channelId": "C01",
                    "userId": "U01",
                    "messageTs": "1700000001.000100"
                }
            }
        }))
        .expect("inbound parsed");
        match inbound {
            SlackSidecarEvent::Inbound(ev) => {
                assert_eq!(ev.connection_id, "default");
                assert_eq!(ev.lease_seq, 7);
                assert_eq!(ev.thread_ts, None);
                assert_eq!(ev.reply_thread_ts.as_deref(), Some("1700000001.000100"));
                assert!(ev.reply_broadcast);
                assert!(ev.from_me);
                assert!(ev.is_bot_message);
            }
            other => panic!("expected Inbound, got {other:?}"),
        }

        // interactive
        assert!(matches!(
            parse_sidecar_event(&json!({
                "type": "interactive",
                "event": {
                    "connectionId": "default",
                    "leaseSeq": 2,
                    "envelopeId": "env-1",
                    "interactionType": "block_actions",
                    "teamId": "T01",
                    "channelId": "C01",
                    "userId": "U01",
                    "actionId": "approve",
                    "actionValue": "yes"
                }
            })),
            Some(SlackSidecarEvent::Interactive(_))
        ));

        // slash_command
        assert!(matches!(
            parse_sidecar_event(&json!({
                "type": "slash_command",
                "event": {
                    "connectionId": "default",
                    "leaseSeq": 2,
                    "envelopeId": "env-2",
                    "teamId": "T01",
                    "channelId": "C01",
                    "userId": "U01",
                    "command": "/goat",
                    "text": "status"
                }
            })),
            Some(SlackSidecarEvent::SlashCommand(_))
        ));

        // status (with token redaction)
        match parse_sidecar_event(&json!({
            "type": "status",
            "status": {
                "state": "reconnecting",
                "lastError": "failed with xoxb-123456-789012-secretval"
            }
        })) {
            Some(SlackSidecarEvent::Status { state, last_error }) => {
                assert_eq!(state, "reconnecting");
                assert!(!last_error.unwrap().contains("secretval"));
            }
            other => panic!("expected Status, got {other:?}"),
        }

        // lease_lost
        assert!(matches!(
            parse_sidecar_event(&json!({
                "type": "lease_lost",
                "leaseSeq": 3,
                "reason": "lease_expired"
            })),
            Some(SlackSidecarEvent::LeaseLost { lease_seq: 3, .. })
        ));

        // revocation / revoked
        assert!(matches!(
            parse_sidecar_event(&json!({
                "type": "revocation",
                "kind": "app_uninstalled"
            })),
            Some(SlackSidecarEvent::Revoked { ref kind }) if kind == "app_uninstalled"
        ));

        // error
        assert!(matches!(
            parse_sidecar_event(&json!({
                "type": "error",
                "code": "ws_err",
                "message": "boom",
                "retryable": false
            })),
            Some(SlackSidecarEvent::Error {
                retryable: false,
                ..
            })
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slack_openraft_sync_call_fails_fast_on_current_thread_runtime_no_deadlock() {
        let dir = TempDir::new().unwrap();
        let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "mac-ct".into(),
        ))
        .await
        .unwrap();
        let backend = OpenRaftControlLeaseBackend::new(cp.clone());
        let err = backend.current_lease("slack.socket/default").expect_err(
            "sync OpenRaft call on current_thread runtime must fail fast instead of deadlocking",
        );
        assert!(
            matches!(err, LeaseError::Backend(ref m) if m.contains("current-thread")),
            "expected explicit current-thread error, got {err:?}"
        );
        cp.shutdown().await;
    }

    // 11. R2-P1-A: Enforce active turn runtime mode ceiling across child delegation (task.create,
    //     thread.launch, schedule.run) AND child wake turns (InputSource::Child)!
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_r2_p1_a_enforces_active_turn_ceiling_across_child_delegation_and_child_wake() {
        let dir = TempDir::new().unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let recorder = ModeRecordingEngineFactory::new(fake.clone());
        let host = open_test_host(dir.path(), recorder.clone());
        host.start(&[]).await.unwrap();

        let factory = MockSidecarFactory::new(true);
        let rt = host.slack_runtime();
        rt.set_sidecar_factory(Some(factory.clone()));
        rt.set_options(fast_options());

        // Create a FullAccess bound bot thread mapped to C_R2_P1A.
        let bot_id = BotId::from("bot-r2-p1a");
        let bot_card = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Bot,
                title: "FullAccess Ops Bot".into(),
                bot_id: Some(bot_id.clone()),
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();

        // Workspace mode defaults unlinked_runtime_mode_ceiling = ApprovalRequired.
        let mut req = ready_save_req("default", SlackAuthMode::Workspace);
        req.bot_bindings = Some(vec![SlackBotBinding {
            channel_id: "C_R2_P1A".into(),
            bot_id,
        }]);
        let saved = rt.save_settings(req).await.unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;

        let session = factory.session(0).unwrap();
        // Unlinked Slack user triggers a turn on the FullAccess bound bot -> clamped to ApprovalRequired!
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvR2P1A1".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C_R2_P1A".into(),
            is_direct_message: false,
            user_id: "U_UNLINKED_P1A".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700010000.000100".into()),
            message_ts: "1700010000.000100".into(),
            reply_broadcast: false,
            text: "delegate a task".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));

        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 1
                && host
                    .runtime_of(&bot_card.id)
                    .is_some_and(|r| r.active_run.is_some())
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[0].0, bot_card.id);
            assert_eq!(
                modes[0].1,
                RuntimeMode::ApprovalRequired,
                "Slack turn on FullAccess bot must run at ApprovalRequired"
            );
        }

        let parent_rt = host.runtime_of(&bot_card.id).unwrap();
        let parent_run_id = parent_rt.active_run.clone().unwrap();
        let caller = crate::api::Caller {
            thread_id: bot_card.id.clone(),
            run_id: parent_run_id,
            process_generation: parent_rt.process_generation,
            kind: ThreadKind::Bot,
        };

        // 1. task.create with runtimeMode: FullAccess MUST be DENIED (`runtime_mode_escalation_denied`)!
        let escalate_args: crate::api::TaskCreateArgs = serde_json::from_value(json!({
            "task": "escalate to full access",
            "runtimeMode": "full-access"
        }))
        .unwrap();
        let escalate_res =
            crate::mcp::remote_dispatch::task_create(&host, &caller, escalate_args).await;
        match escalate_res {
            crate::api::SurfaceResult::Error { error } => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "runtime_mode_escalation_denied");
            }
            other => {
                panic!("expected runtime_mode_escalation_denied for task.create, got {other:?}")
            }
        }

        // 2. thread.launch with runtimeMode: FullAccess MUST also be DENIED!
        let launch_escalate: crate::api::ThreadLaunchArgs = serde_json::from_value(json!({
            "title": "Escalate Launch",
            "runtimeMode": "full-access"
        }))
        .unwrap();
        let launch_res =
            crate::mcp::remote_dispatch::thread_launch(&host, &caller, launch_escalate).await;
        match launch_res {
            crate::api::SurfaceResult::Error { error } => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "runtime_mode_escalation_denied");
            }
            other => {
                panic!("expected runtime_mode_escalation_denied for thread.launch, got {other:?}")
            }
        }

        // 3. schedule.run MUST be DENIED during the clamped ApprovalRequired turn!
        let sched_res = crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            &host,
            &caller,
            "schedule.run",
            None,
            true,
        )
        .await;
        match sched_res {
            Err(crate::api::SurfaceResult::Error { error }) => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "not_allowed");
            }
            other => panic!("expected schedule.run denied during clamped turn, got {other:?}"),
        }

        // 4. task.create with runtimeMode: None MUST create child at ApprovalRequired (NOT FullAccess)!
        let default_args: crate::api::TaskCreateArgs = serde_json::from_value(json!({
            "task": "run bounded helper task",
            "mode": "async"
        }))
        .unwrap();
        let created = crate::mcp::remote_dispatch::task_create(&host, &caller, default_args).await;
        let child_id = match created {
            crate::api::SurfaceResult::Ok { value, .. } => {
                ThreadId::from(value["started"]["childThreadId"].as_str().unwrap())
            }
            other => panic!("expected task.create Ok, got {other:?}"),
        };
        let child_card = host.inner.store.card(&child_id).unwrap();
        assert_eq!(
            child_card.engine.runtime_mode,
            RuntimeMode::ApprovalRequired,
            "child created during clamped Slack turn must inherit ApprovalRequired, not FullAccess"
        );

        // Wait for child's turn to start and record its mode too.
        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 2
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[1].0, child_id);
            assert_eq!(modes[1].1, RuntimeMode::ApprovalRequired);
        }

        // Finish parent's original Slack turn first so parent becomes Idle.
        let parent_turn_id = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == bot_card.id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &bot_card.id,
            EngineEvent::TurnFinished {
                turn_id: parent_turn_id,
                outcome: TurnOutcome::Done,
            },
        );
        wait_until(Duration::from_secs(3), || {
            host.runtime_of(&bot_card.id)
                .is_none_or(|r| r.active_run.is_none())
        })
        .await;

        // 5. Now finish the child turn -> parent wakes via InputSource::Child -> parent's wake
        //    turn MUST ALSO run at ApprovalRequired (NEVER escaping to FullAccess)!
        let child_turn_id = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == child_id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &child_id,
            EngineEvent::TurnFinished {
                turn_id: child_turn_id,
                outcome: TurnOutcome::Done,
            },
        );

        wait_until(Duration::from_secs(5), || {
            recorder.recorded_modes.lock().unwrap().len() == 3
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[2].0, bot_card.id);
            assert_eq!(
                modes[2].1,
                RuntimeMode::ApprovalRequired,
                "parent wake turn from child spawned during clamped Slack turn MUST stay ApprovalRequired!"
            );
        }

        host.shutdown().await;
    }

    // 12. R2-P2-C: Consecutive top-level DMs reuse the SAME GOAT thread (including across restarts).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_r2_p2_c_consecutive_top_level_dms_reuse_same_goat_thread() {
        let dir = TempDir::new().unwrap();
        let fake1 = Arc::new(FakeEngine::new(FakeScript {
            turn_ms: 10,
            ..FakeScript::default()
        }));
        let host1 = open_test_host(dir.path(), fake1.clone());
        host1.start(&[]).await.unwrap();

        let factory1 = MockSidecarFactory::new(true);
        let rt1 = host1.slack_runtime();
        rt1.set_sidecar_factory(Some(factory1.clone()));
        rt1.set_options(fast_options());

        let saved = rt1
            .save_settings(ready_save_req("default", SlackAuthMode::Workspace))
            .await
            .unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;
        let session1 = factory1.session(0).unwrap();

        // First top-level DM (thread_ts = None)
        session1.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvDmCont1".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "D01CONT".into(),
            is_direct_message: true,
            user_id: "U_DM_USER".into(),
            thread_ts: None,
            reply_thread_ts: None,
            message_ts: "1700020001.000100".into(),
            reply_broadcast: false,
            text: "first dm message".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            !factory1.sent_messages.lock().unwrap().is_empty()
        })
        .await;

        let first_dm_threads: Vec<ThreadId> = fake1
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                crate::engine::fake::FakeCall::Turn { thread_id, .. } => Some(thread_id),
                _ => None,
            })
            .collect();
        assert_eq!(first_dm_threads.len(), 1);
        let dm_thread_id = first_dm_threads[0].clone();

        // Second consecutive top-level DM (different message_ts, still thread_ts = None)
        session1.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvDmCont2".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "D01CONT".into(),
            is_direct_message: true,
            user_id: "U_DM_USER".into(),
            thread_ts: None,
            reply_thread_ts: None,
            message_ts: "1700020002.000200".into(),
            reply_broadcast: false,
            text: "second dm message".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            factory1.sent_messages.lock().unwrap().len() >= 2
        })
        .await;

        let all_dm_turns: Vec<ThreadId> = fake1
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                crate::engine::fake::FakeCall::Turn { thread_id, .. } => Some(thread_id),
                _ => None,
            })
            .collect();
        assert_eq!(all_dm_turns.len(), 2);
        assert_eq!(
            all_dm_turns[0], all_dm_turns[1],
            "consecutive top-level DMs MUST reuse the same GOAT thread"
        );
        // Verify persisted under `"dm"` key and NOT leaking into channel tracked_thread_keys!
        assert_eq!(
            rt1.manager()
                .get_conversation_thread("default", "D01CONT", "dm")
                .unwrap()
                .as_deref(),
            Some(dm_thread_id.as_str())
        );
        assert!(
            !rt1.manager()
                .list_tracked_thread_keys("default", 100)
                .unwrap()
                .contains(&"D01CONT:dm".to_owned())
        );

        host1.shutdown().await;
    }

    // 13. R2-P2-D: Unlinked user posting passively in a tracked channel thread does NOT get spammed,
    //     whereas direct @mention / DM DOES get the link instruction reply.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_r2_p2_d_passive_unlinked_tracked_thread_message_does_not_spam_not_linked_reply()
    {
        let dir = TempDir::new().unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let host = open_test_host(dir.path(), fake);
        host.start(&[]).await.unwrap();

        let factory = MockSidecarFactory::new(true);
        let rt = host.slack_runtime();
        rt.set_sidecar_factory(Some(factory.clone()));
        rt.set_options(fast_options());

        let saved = rt
            .save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;
        let session = factory.session(0).unwrap();

        // Passive reply by unlinked colleague in a tracked channel thread (was_direct_address = false)
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvPassiveUnlinked".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C01TRACKED".into(),
            is_direct_message: false,
            user_id: "U_COLLEAGUE".into(),
            thread_ts: Some("1700030000.000100".into()),
            reply_thread_ts: Some("1700030000.000100".into()),
            message_ts: "1700030001.000200".into(),
            reply_broadcast: false,
            text: "just chatting with teammates in thread".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: false,
        }));
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(
            factory.sent_messages.lock().unwrap().is_empty(),
            "passive message from unlinked user in tracked thread MUST NOT spam not-linked reply"
        );

        // Direct @mention by unlinked user (was_direct_address = true) -> DOES get link instructions!
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvDirectUnlinked".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C01TRACKED".into(),
            is_direct_message: false,
            user_id: "U_COLLEAGUE".into(),
            thread_ts: Some("1700030000.000100".into()),
            reply_thread_ts: Some("1700030000.000100".into()),
            message_ts: "1700030002.000300".into(),
            reply_broadcast: false,
            text: "hey bot help me".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            factory.sent_messages.lock().unwrap().len() == 1
        })
        .await;
        assert!(
            factory.sent_messages.lock().unwrap()[0]
                .2
                .contains("link <CODE>")
        );

        host.shutdown().await;
    }

    // 14. R2-P2-E: Batched/steered Slack inputs from two distinct channels/threads on a shared
    //     bound bot thread enqueue replies to BOTH distinct reply addresses!
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_r2_p2_e_batched_and_steered_slack_inputs_reply_to_all_distinct_conversations() {
        let dir = TempDir::new().unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let host = open_test_host(dir.path(), fake.clone());
        host.start(&[]).await.unwrap();

        let factory = MockSidecarFactory::new(true);
        let rt = host.slack_runtime();
        rt.set_sidecar_factory(Some(factory.clone()));
        rt.set_options(fast_options());

        // Shared bound bot thread in Steer mode serving two distinct channels (C_ALPHA & C_BETA).
        let bot_id = BotId::from("bot-multi-reply");
        let bot_card = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Bot,
                title: "Shared Multi-Channel Bot".into(),
                bot_id: Some(bot_id.clone()),
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();
        host.append(
            &bot_card.id,
            vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    follow_up_mode: Some(FollowUpMode::Steer),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();

        let mut req = ready_save_req("default", SlackAuthMode::Workspace);
        req.bot_bindings = Some(vec![
            SlackBotBinding {
                channel_id: "C_ALPHA".into(),
                bot_id: bot_id.clone(),
            },
            SlackBotBinding {
                channel_id: "C_BETA".into(),
                bot_id,
            },
        ]);
        let saved = rt.save_settings(req).await.unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;

        let session = factory.session(0).unwrap();
        // First Slack message from C_ALPHA starts the run.
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvMulti1".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C_ALPHA".into(),
            is_direct_message: false,
            user_id: "U_A".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700040001.000100".into()),
            message_ts: "1700040001.000100".into(),
            reply_broadcast: false,
            text: "question from alpha".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            host.runtime_of(&bot_card.id)
                .is_some_and(|r| r.active_run.is_some())
        })
        .await;

        // Second Slack message from C_BETA steers into the SAME active run!
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvMulti2".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C_BETA".into(),
            is_direct_message: false,
            user_id: "U_B".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700040002.000200".into()),
            message_ts: "1700040002.000200".into(),
            reply_broadcast: false,
            text: "steered question from beta".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));
        wait_until(Duration::from_secs(3), || {
            fake.calls()
                .iter()
                .any(|c| matches!(c, crate::engine::fake::FakeCall::Steer { .. }))
        })
        .await;

        let turn_id = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn { turn_id, .. } => Some(turn_id),
                _ => None,
            })
            .unwrap();
        let now = crate::util::now_rfc3339();
        fake.emit(
            &bot_card.id,
            EngineEvent::ItemCompleted {
                turn_id: turn_id.clone(),
                item: Box::new(goat2_contracts::TurnItem {
                    id: goat2_contracts::ItemId::new("item-multi-ans"),
                    thread_id: bot_card.id.clone(),
                    run_id: None,
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 1,
                    status: goat2_contracts::TurnItemStatus::Completed,
                    title: None,
                    started_at: Some(now.clone()),
                    completed_at: Some(now.clone()),
                    updated_at: now,
                    body: goat2_contracts::TurnItemBody::AssistantMessage {
                        text: "Combined answer for both channels".into(),
                        phase: Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
                        delivery: None,
                        message_id: goat2_contracts::MessageId::new("msg-multi-ans"),
                        attachments: None,
                        streaming: false,
                    },
                }),
                locator: None,
            },
        );
        fake.emit(
            &bot_card.id,
            EngineEvent::TurnFinished {
                turn_id,
                outcome: TurnOutcome::Done,
            },
        );

        wait_until(Duration::from_secs(3), || {
            factory.sent_messages.lock().unwrap().len() == 2
        })
        .await;
        let sent = factory.sent_messages.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        let alpha = sent
            .iter()
            .find(|(_, addr, _)| addr.channel_id == "C_ALPHA")
            .expect("reply to C_ALPHA must be delivered");
        let beta = sent
            .iter()
            .find(|(_, addr, _)| addr.channel_id == "C_BETA")
            .expect("reply to C_BETA must be delivered");
        assert_eq!(alpha.1.thread_ts.as_deref(), Some("1700040001.000100"));
        assert_eq!(beta.1.thread_ts.as_deref(), Some("1700040002.000200"));
        assert_eq!(alpha.2, "Combined answer for both channels");
        assert_eq!(beta.2, "Combined answer for both channels");

        host.shutdown().await;
    }

    // 15. Backend P3: PreDispatch send error retries cleanly while PostDispatch becomes Ambiguous
    //     DeadLetter; shutdown() prevents late save_settings from spawning a supervisor.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_p3_pre_vs_post_dispatch_send_errors_and_shutdown_blocks_late_save_settings() {
        let dir = TempDir::new().unwrap();
        let backend = Arc::new(OpenRaftControlLeaseBackend::new(
            ControlPlaneHandle::disabled(),
        ));
        let rt = SlackRuntime::open(dir.path(), "mac-p3", backend);
        rt.set_options(fast_options());

        let factory = MockSidecarFactory::new(true);
        let pre_attempts = Arc::new(AtomicUsize::new(0));
        let post_attempts = Arc::new(AtomicUsize::new(0));
        let pre_clone = Arc::clone(&pre_attempts);
        let post_clone = Arc::clone(&post_attempts);
        factory.set_send_handler(Arc::new(move |_, addr, _| {
            if addr.channel_id == "C_PRE" {
                let n = pre_clone.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    return Err(SlackSidecarSendError::PreDispatch(
                        "Slack sidecar stdin closed".into(),
                    ));
                }
                return Ok(SlackDeliveryResult::Delivered {
                    slack_message_ts: "1700050000.000100".into(),
                });
            }
            post_clone.fetch_add(1, Ordering::SeqCst);
            Err(SlackSidecarSendError::PostDispatch(
                "Slack sidecar RPC slack.send timed out".into(),
            ))
        }));
        rt.set_sidecar_factory(Some(factory.clone()));

        rt.save_settings(ready_save_req("default", SlackAuthMode::Linked))
            .await
            .unwrap();

        // PreDispatch failure -> stays retryable -> succeeds on retry!
        rt.on_turn_completed(
            &ThreadId::from("thr-pre"),
            &goat2_contracts::RunId::new("run-pre"),
            None,
            "default",
            ReplyAddress {
                channel_id: "C_PRE".into(),
                thread_ts: Some("1700050000.000001".into()),
                team_id: Some("T01MOCK".into()),
                reply_broadcast: false,
            },
            "Retryable pre-dispatch message",
        )
        .await;
        // PostDispatch failure -> immediately Ambiguous DeadLetter, never retried!
        rt.on_turn_completed(
            &ThreadId::from("thr-post"),
            &goat2_contracts::RunId::new("run-post"),
            None,
            "default",
            ReplyAddress {
                channel_id: "C_POST".into(),
                thread_ts: Some("1700050000.000002".into()),
                team_id: Some("T01MOCK".into()),
                reply_broadcast: false,
            },
            "Ambiguous post-dispatch message",
        )
        .await;

        wait_until(Duration::from_secs(3), || {
            let entries = rt.manager().outbox().list_by_connection("default").unwrap();
            let pre_done = entries.iter().any(|e| {
                e.reply_address.channel_id == "C_PRE" && e.status == SlackOutboxStatus::Delivered
            });
            let post_dead = entries.iter().any(|e| {
                e.reply_address.channel_id == "C_POST" && e.status == SlackOutboxStatus::DeadLetter
            });
            pre_done && post_dead
        })
        .await;

        assert!(
            pre_attempts.load(Ordering::SeqCst) >= 2,
            "PreDispatch error must be retried until delivered"
        );
        assert_eq!(
            post_attempts.load(Ordering::SeqCst),
            1,
            "PostDispatch error must NEVER be retried"
        );

        // Shutdown runtime, then verify late save_settings & reconnect are refused with 0 new spawns!
        rt.shutdown().await;
        let spawns_before = factory.spawn_count();
        assert_eq!(rt.active_connection_count(), 0);
        assert!(
            rt.save_settings(ready_save_req("default", SlackAuthMode::Linked))
                .await
                .is_err(),
            "save_settings after shutdown must be refused"
        );
        assert!(
            rt.reconnect("default").await.is_err(),
            "reconnect after shutdown must be refused"
        );
        assert_eq!(
            factory.spawn_count(),
            spawns_before,
            "shutdown must prevent any late supervisor/sidecar spawns"
        );
        assert_eq!(rt.active_connection_count(), 0);
    }

    // 14. R3-P1-A + R3-P3: Clamped turn cannot escalate via thread.send, continueFrom,
    //     thread_send_remote, control/gate.rs, grants.rs (TerminalOperate), worktree_remove,
    //     html_render(path), or provider.list; and child_wake_ceilings cleans up after child wake!
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_r3_p1_a_clamped_turn_cannot_escalate_via_thread_send_continue_from_or_control_gates()
     {
        use crate::api::McpHost;
        use goat2_contracts::{ItemId, ParentRef};

        let dir = TempDir::new().unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let recorder = ModeRecordingEngineFactory::new(fake.clone());
        let host = open_test_host(dir.path(), recorder.clone());
        host.start(&[]).await.unwrap();

        let factory = MockSidecarFactory::new(true);
        let rt = host.slack_runtime();
        rt.set_sidecar_factory(Some(factory.clone()));
        rt.set_options(fast_options());

        // Create a FullAccess bound bot thread mapped to C_R3_P1A.
        let bot_id = BotId::from("bot-r3-p1a");
        let bot_card = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Bot,
                title: "FullAccess Ops Bot R3".into(),
                bot_id: Some(bot_id.clone()),
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();

        // Pre-existing FullAccess child worker #1 (for thread.send) and #2 (for continueFrom).
        let existing_child = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Worker,
                title: "Pre-existing FullAccess Child".into(),
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: bot_card.id.clone(),
                    by_item_id: ItemId::new("preexisting-child-1"),
                }),
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();

        let review_child = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Worker,
                title: "Pre-existing FullAccess Review Child".into(),
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: bot_card.id.clone(),
                    by_item_id: ItemId::new("preexisting-review-child"),
                }),
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();

        let mut req = ready_save_req("default", SlackAuthMode::Workspace);
        req.bot_bindings = Some(vec![SlackBotBinding {
            channel_id: "C_R3_P1A".into(),
            bot_id,
        }]);
        let saved = rt.save_settings(req).await.unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;

        let session = factory.session(0).unwrap();
        // Unlinked Slack user triggers a turn on the FullAccess bound bot -> clamped to ApprovalRequired.
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvR3P1A1".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C_R3_P1A".into(),
            is_direct_message: false,
            user_id: "U_UNLINKED_R3".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700060000.000100".into()),
            message_ts: "1700060000.000100".into(),
            reply_broadcast: false,
            text: "try all escalation paths".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));

        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 1
                && host
                    .runtime_of(&bot_card.id)
                    .is_some_and(|r| r.active_run.is_some())
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[0].0, bot_card.id);
            assert_eq!(modes[0].1, RuntimeMode::ApprovalRequired);
        }

        let parent_rt = host.runtime_of(&bot_card.id).unwrap();
        let caller = crate::api::Caller {
            thread_id: bot_card.id.clone(),
            run_id: parent_rt.active_run.clone().unwrap(),
            process_generation: parent_rt.process_generation,
            kind: ThreadKind::Bot,
        };

        // 1. Control gate (`environment.settings_update` & `machine.forget`) MUST NOT bypass approval!
        for path in ["environment.settings_update", "machine.forget"] {
            let res =
                crate::control::gate::fence_and_authorize_write(&host, &caller, path, None).await;
            match res {
                Err(crate::api::SurfaceResult::NeedsHuman { .. }) => {}
                other => panic!(
                    "expected NeedsHuman (no FullAccess bypass) for {path} during clamped turn, got {other:?}"
                ),
            }
        }

        // 2. `authorize_worktree_remover` via `worktree_remove` MUST deny during clamped turn!
        let wt_args: crate::api::WorktreeRemoveArgs = serde_json::from_value(json!({
            "path": dir.path().display().to_string(),
            "clientRequestId": "wt-rm-r3-p1a"
        }))
        .unwrap();
        match McpHost::worktree_remove(&host, &caller, wt_args).await {
            crate::api::SurfaceResult::Error { error } => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "not_allowed");
            }
            other => panic!("expected worktree_remove denied during clamped turn, got {other:?}"),
        }

        // 3. `grants.rs` (`TerminalOperate`) MUST deny during clamped turn!
        match host
            .require_grant(
                &caller,
                crate::grants::Grant::TerminalOperate,
                "terminal.write",
            )
            .await
        {
            Err(crate::api::SurfaceResult::Error { error }) => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
            }
            other => panic!("expected TerminalOperate denied during clamped turn, got {other:?}"),
        }

        // 4. `html_render` with `path` MUST deny during clamped turn!
        let html_args: crate::api::HtmlRenderArgs = serde_json::from_value(json!({
            "path": dir.path().join("page.html").display().to_string(),
            "title": "Test Page",
            "height": 400
        }))
        .unwrap();
        match McpHost::html_render(&host, &caller, html_args).await {
            crate::api::SurfaceResult::Error { error } => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "capability_denied");
            }
            other => panic!("expected html_render(path) denied during clamped turn, got {other:?}"),
        }

        // 5. `provider.list` MUST report effective clamped mode (`approval-required`), not `full-access`!
        let _prov_rx = host.providers_subscribe();
        wait_until(Duration::from_secs(3), || {
            host.inner.providers.current().is_some()
        })
        .await;
        let prov_args: crate::api::ProviderListArgs = serde_json::from_value(json!({})).unwrap();
        match McpHost::provider_list(&host, &caller, prov_args).await {
            crate::api::SurfaceResult::Ok { value, .. } => {
                assert_eq!(
                    value["runtimeMode"],
                    json!("approval-required"),
                    "provider.list must report clamped runtimeMode"
                );
            }
            other => panic!("expected provider.list Ok, got {other:?}"),
        }

        // 6. `thread_send_remote` MUST refuse with `runtime_mode_escalation_denied` during clamped turn!
        let remote_send_args: crate::api::ThreadSendArgs = serde_json::from_value(json!({
            "threadId": "thr-remote-fullaccess",
            "text": "run remote command"
        }))
        .unwrap();
        match crate::mcp::remote_dispatch::thread_send_remote(
            &host,
            &caller,
            "peer-remote",
            remote_send_args,
        )
        .await
        {
            crate::api::SurfaceResult::Error { error } => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "runtime_mode_escalation_denied");
            }
            other => panic!(
                "expected runtime_mode_escalation_denied for thread_send_remote, got {other:?}"
            ),
        }

        // 7. `thread.send` to pre-existing FullAccess child MUST run child clamped at ApprovalRequired
        //    AND keep the parent's wake turn clamped at ApprovalRequired!
        let send_args: crate::api::ThreadSendArgs = serde_json::from_value(json!({
            "threadId": existing_child.id.as_str(),
            "text": "execute via pre-existing FullAccess child"
        }))
        .unwrap();
        match McpHost::thread_send(&host, &caller, send_args).await {
            crate::api::SurfaceResult::Ok { .. } => {}
            other => panic!("expected local thread.send Ok, got {other:?}"),
        }

        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 2
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[1].0, existing_child.id);
            assert_eq!(
                modes[1].1,
                RuntimeMode::ApprovalRequired,
                "pre-existing FullAccess child driven by clamped thread.send MUST run at ApprovalRequired"
            );
        }
        assert!(
            host.child_wake_ceilings_len() >= 1,
            "child_wake_ceilings must track the driven child while it is running"
        );

        // Finish parent's Slack turn so parent becomes idle before child reports back.
        let parent_turn_1 = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == bot_card.id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &bot_card.id,
            EngineEvent::TurnFinished {
                turn_id: parent_turn_1,
                outcome: TurnOutcome::Done,
            },
        );
        wait_until(Duration::from_secs(3), || {
            host.runtime_of(&bot_card.id)
                .is_none_or(|r| r.active_run.is_none())
        })
        .await;

        // Finish existing_child's turn -> parent wakes via InputSource::Child!
        let child_turn_1 = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == existing_child.id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &existing_child.id,
            EngineEvent::TurnFinished {
                turn_id: child_turn_1,
                outcome: TurnOutcome::Done,
            },
        );

        wait_until(Duration::from_secs(5), || {
            recorder.recorded_modes.lock().unwrap().len() == 3
                && host
                    .runtime_of(&bot_card.id)
                    .is_some_and(|r| r.active_run.is_some())
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[2].0, bot_card.id);
            assert_eq!(
                modes[2].1,
                RuntimeMode::ApprovalRequired,
                "parent wake turn from pre-existing FullAccess child MUST stay ApprovalRequired"
            );
        }
        // R3-P3 cleanup: once child finished and parent accepted its wake, child_wake_ceilings is cleared!
        assert_eq!(
            host.child_wake_ceilings_len(),
            0,
            "child_wake_ceilings must be cleaned up once child reaches idle and parent captures wake ceiling"
        );

        // 8. During that clamped wake turn, `continueFrom` targeting pre-existing FullAccess review
        //    child MUST deny explicit `runtimeMode: full-access`, AND when invoked without escalation
        //    MUST run the review child clamped at ApprovalRequired AND keep the next parent wake clamped!
        let wake_rt = host.runtime_of(&bot_card.id).unwrap();
        let wake_caller = crate::api::Caller {
            thread_id: bot_card.id.clone(),
            run_id: wake_rt.active_run.clone().unwrap(),
            process_generation: wake_rt.process_generation,
            kind: ThreadKind::Bot,
        };

        let continue_escalate: crate::api::TaskCreateArgs = serde_json::from_value(json!({
            "task": "continue review with full access",
            "role": "review",
            "continueFrom": review_child.id.as_str(),
            "runtimeMode": "full-access"
        }))
        .unwrap();
        match crate::mcp::remote_dispatch::task_create(&host, &wake_caller, continue_escalate).await
        {
            crate::api::SurfaceResult::Error { error } => {
                assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "runtime_mode_escalation_denied");
            }
            other => panic!(
                "expected runtime_mode_escalation_denied for continueFrom with full-access, got {other:?}"
            ),
        }

        let continue_args: crate::api::TaskCreateArgs = serde_json::from_value(json!({
            "task": "continue review round bounded",
            "role": "review",
            "mode": "async",
            "continueFrom": review_child.id.as_str()
        }))
        .unwrap();
        match crate::mcp::remote_dispatch::task_create(&host, &wake_caller, continue_args).await {
            crate::api::SurfaceResult::Ok { .. } => {}
            other => panic!("expected continueFrom Ok, got {other:?}"),
        }

        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 4
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[3].0, review_child.id);
            assert_eq!(
                modes[3].1,
                RuntimeMode::ApprovalRequired,
                "continueFrom on pre-existing FullAccess child MUST run at ApprovalRequired"
            );
        }

        // Finish parent's wake turn so parent is idle before review_child completes.
        let parent_turn_2 = fake
            .calls()
            .into_iter()
            .rev()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == bot_card.id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &bot_card.id,
            EngineEvent::TurnFinished {
                turn_id: parent_turn_2,
                outcome: TurnOutcome::Done,
            },
        );
        wait_until(Duration::from_secs(3), || {
            host.runtime_of(&bot_card.id)
                .is_none_or(|r| r.active_run.is_none())
        })
        .await;

        let review_turn_1 = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == review_child.id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &review_child.id,
            EngineEvent::TurnFinished {
                turn_id: review_turn_1,
                outcome: TurnOutcome::Done,
            },
        );

        wait_until(Duration::from_secs(5), || {
            recorder.recorded_modes.lock().unwrap().len() == 5
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            assert_eq!(modes[4].0, bot_card.id);
            assert_eq!(
                modes[4].1,
                RuntimeMode::ApprovalRequired,
                "parent wake turn after continueFrom on FullAccess child MUST stay ApprovalRequired"
            );
        }
        assert_eq!(
            host.child_wake_ceilings_len(),
            0,
            "child_wake_ceilings must be empty after continueFrom child completes"
        );

        host.shutdown().await;
    }

    // 18. R4-P1-A & R4-P2-A: A clamped Slack turn sending a `caller_run` InputSource::System
    //     steer (the exact `thread.send_attachments` path) whose steer is declined MUST run the
    //     queued follow-up turn clamped at ApprovalRequired (never FullAccess), AND `fork_thread`
    //     during a clamped turn MUST cap the forked thread's runtime_mode at the clamped mode.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_r4_p1_a_caller_run_steer_declined_and_thread_fork_stay_clamped() {
        let dir = TempDir::new().unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let recorder = ModeRecordingEngineFactory::new(fake.clone());
        recorder
            .decline_steers
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let host = open_test_host(dir.path(), recorder.clone());
        host.start(&[]).await.unwrap();

        let factory = MockSidecarFactory::new(true);
        let rt = host.slack_runtime();
        rt.set_sidecar_factory(Some(factory.clone()));
        rt.set_options(fast_options());

        let bot_id = BotId::from("bot-r4-attach");
        let bot_card = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::Bot,
                title: "FullAccess Bot R4".into(),
                bot_id: Some(bot_id.clone()),
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();

        let mut req = ready_save_req("default", SlackAuthMode::Workspace);
        req.unlinked_runtime_mode_ceiling = Some(RuntimeMode::ApprovalRequired);
        req.bot_bindings = Some(vec![SlackBotBinding {
            channel_id: "C01R4ATTACH".into(),
            bot_id,
        }]);
        let saved = rt.save_settings(req).await.unwrap();
        let lease_seq = saved.lease.unwrap().lease_seq;
        let session = factory.session(0).unwrap();

        // Trigger a clamped ApprovalRequired Slack turn on the FullAccess bot.
        session.emit(SlackSidecarEvent::Inbound(SlackSidecarInbound {
            connection_id: "default".into(),
            lease_seq,
            event_id: Some("EvR4Clamped".into()),
            client_msg_id: None,
            team_id: "T01MOCK".into(),
            channel_id: "C01R4ATTACH".into(),
            is_direct_message: false,
            user_id: "U_UNLINKED_R4".into(),
            thread_ts: None,
            reply_thread_ts: Some("1700060000.000100".into()),
            message_ts: "1700060000.000100".into(),
            reply_broadcast: false,
            text: "send an attachment to yourself".into(),
            from_me: false,
            is_bot_message: false,
            was_direct_address: true,
        }));

        wait_until(Duration::from_secs(3), || {
            recorder.recorded_modes.lock().unwrap().len() == 1
                && host
                    .runtime_of(&bot_card.id)
                    .is_some_and(|r| r.active_run.is_some())
        })
        .await;
        assert_eq!(
            recorder.recorded_modes.lock().unwrap()[0].1,
            RuntimeMode::ApprovalRequired
        );

        let rt_snap = host.runtime_of(&bot_card.id).unwrap();
        let active_run = rt_snap.active_run.clone().unwrap();

        // 1. R4-P2-A: Create a FullAccess source thread with one finished run, then call
        //    fork_thread with parent = bot_card.id during the clamped turn. It MUST cap
        //    the forked thread's runtime_mode at ApprovalRequired (NOT FullAccess).
        let fork_source = create_thread(
            &host,
            None,
            NewThread {
                kind: ThreadKind::User,
                title: "FullAccess Fork Source".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: EngineConfig {
                    provider_instance_id: ProviderInstanceId("codex".into()),
                    model_selection: ModelSelection {
                        instance_id: ProviderInstanceId("codex".into()),
                        model: "gpt-6-astra".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                project_id: None,
            },
        )
        .unwrap();
        let (stx, srx) = tokio::sync::oneshot::channel();
        assert!(host.send(
            &fork_source.id,
            crate::core::actor::Msg::Input(
                crate::core::actor::NewInput {
                    caller_run: None,
                    from: InputSource::User,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: "seed source run".into(),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: "r4-fork-seed".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                },
                stx,
            ),
        ));
        srx.await.unwrap().unwrap();
        wait_until(Duration::from_secs(3), || {
            fake.calls().iter().any(|c| {
                matches!(
                    c,
                    crate::engine::fake::FakeCall::Turn { thread_id, .. }
                        if *thread_id == fork_source.id
                )
            })
        })
        .await;
        let source_turn = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == fork_source.id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &fork_source.id,
            EngineEvent::TurnFinished {
                turn_id: source_turn,
                outcome: TurnOutcome::Done,
            },
        );
        wait_until(Duration::from_secs(3), || {
            host.runtime_of(&fork_source.id)
                .is_none_or(|r| r.active_run.is_none())
        })
        .await;

        let forked_id = crate::core::fork::coordinator::fork_thread(
            &host,
            "r4-fork-clamped".into(),
            fork_source.id.clone(),
            Some(bot_card.id.clone()),
            None,
            Some("Forked from clamped turn".into()),
            None,
        )
        .await
        .expect("fork_thread succeeds");
        let forked_card = host.inner.store.card(&forked_id).expect("forked card");
        assert_eq!(
            forked_card.engine.runtime_mode,
            RuntimeMode::ApprovalRequired,
            "thread.fork from a clamped turn MUST cap runtime_mode at ApprovalRequired"
        );

        // 2. R4-P1-A: Send a `caller_run` System Steer (the exact `thread.send_attachments` path)
        //    on the same thread while the steer-declining engine is running the clamped turn.
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(host.send(
            &bot_card.id,
            crate::core::actor::Msg::Input(
                crate::core::actor::NewInput {
                    caller_run: Some(crate::core::commands::CallerRun {
                        thread_id: bot_card.id.clone(),
                        run_id: active_run,
                        process_generation: rt_snap.process_generation,
                    }),
                    from: InputSource::System,
                    created_by: None,
                    sender_thread_id: Some(bot_card.id.clone()),
                    creation_source: Some(goat2_contracts::CreationSource::Mcp),
                    text: "follow-up from thread.send_attachments".into(),
                    attachments: Vec::new(),
                    mode: Some(goat2_contracts::InputMode::Steer),
                    client_request_id: "r4-send-attachments-1".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                },
                tx,
            ),
        ));
        rx.await.unwrap().expect("send_attachments input accepted");

        // Wait until the steer attempt is declined and re-queued for the next turn.
        wait_until(Duration::from_secs(3), || {
            !recorder.recorded_steers.lock().unwrap().is_empty()
        })
        .await;

        // Finish turn 1 so the declined steer runs as turn 2.
        let turn_1 = fake
            .calls()
            .into_iter()
            .find_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == bot_card.id => Some(turn_id),
                _ => None,
            })
            .unwrap();
        fake.emit(
            &bot_card.id,
            EngineEvent::TurnFinished {
                turn_id: turn_1,
                outcome: TurnOutcome::Done,
            },
        );

        wait_until(Duration::from_secs(5), || {
            recorder
                .recorded_modes
                .lock()
                .unwrap()
                .iter()
                .filter(|(tid, _, _)| *tid == bot_card.id)
                .count()
                == 2
        })
        .await;
        {
            let modes = recorder.recorded_modes.lock().unwrap();
            let bot_modes: Vec<_> = modes
                .iter()
                .filter(|(tid, _, _)| *tid == bot_card.id)
                .collect();
            assert_eq!(
                bot_modes[1].1,
                RuntimeMode::ApprovalRequired,
                "declined caller_run steer (thread.send_attachments) MUST run next turn at ApprovalRequired, never FullAccess"
            );
        }

        host.shutdown().await;
    }
}
