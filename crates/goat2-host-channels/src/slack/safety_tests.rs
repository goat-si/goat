//! Delivery-safety tests for the Slack channel core (S4a): unknown-outcome replies are never
//! resent, the bot's own messages never re-enter as input, long replies are split at 3,500
//! UTF-16 units, and inbound dedup keys are recorded only once the host has committed the input.

use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{ReplyAddress, SlackOutboxStatus};

use super::outbox::{OutboxEnqueueRequest, SlackOutboxLedger};
use super::tests_support::{
    T0, configure_ready_connection, new_test_manager, sample_reply_address,
};
use super::{SlackDeliveryResult, SlackInboundEvent, SlackIngestOutcome};
use crate::slack_native::format::chunk_slack_message;

pub(super) fn linked_event(
    connection_id: &str,
    seq: u64,
    event_id: &str,
    ts: &str,
) -> SlackInboundEvent {
    SlackInboundEvent {
        connection_id: connection_id.into(),
        holder_machine_id: "mac-1".into(),
        lease_seq: seq,
        event_id: Some(event_id.into()),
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
        message_ts: ts.into(),
        reply_broadcast: false,
        text: "status check".into(),
        requested_runtime_mode: None,
    }
}

#[test]
fn in_flight_reply_left_by_a_crashed_holder_becomes_ambiguous_and_is_never_reclaimed() {
    let ledger = SlackOutboxLedger::open_in_memory().unwrap();
    let queued = ledger
        .enqueue(
            OutboxEnqueueRequest {
                connection_id: "conn-1".into(),
                idempotency_key: "reply-1".into(),
                lease_seq: 2,
                reply_address: sample_reply_address(),
                text: "Deployed".into(),
                max_attempts: None,
            },
            T0,
        )
        .unwrap();
    // Holder 2 claimed it (the HTTP call may have reached Slack), then crashed.
    assert_eq!(ledger.claim_due("conn-1", 2, T0 + 10, 10).unwrap().len(), 1);

    // The next holder settles rows it cannot know the outcome of as ambiguous, never pending.
    assert_eq!(
        ledger
            .mark_stale_in_flight_ambiguous("conn-1", 3, T0 + 20)
            .unwrap(),
        1
    );
    let row = ledger.get(&queued.entry.outbox_id).unwrap().unwrap();
    assert_eq!(row.status, SlackOutboxStatus::Ambiguous);
    assert!(
        ledger
            .claim_due("conn-1", 3, T0 + 10_000_000, 10)
            .unwrap()
            .is_empty(),
        "an ambiguous reply must never be claimed for another send"
    );
}

#[test]
fn start_after_crash_marks_in_flight_rows_ambiguous_instead_of_requeueing() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-crash", None);
    let started = mgr.start_connection("slack-crash", "mac-1", T0).unwrap();
    let seq = started.lease.unwrap().lease_seq;
    let queued = mgr
        .enqueue_reply(
            "slack-crash",
            "mac-1",
            seq,
            "reply-crash",
            sample_reply_address(),
            "Half sent",
            T0 + 1,
        )
        .unwrap();
    mgr.outbox()
        .claim_due("slack-crash", seq, T0 + 2, 10)
        .unwrap();

    // Restart: the lease moves on, and the row the old holder was sending is ambiguous.
    mgr.reconnect_connection("slack-crash", "mac-1", T0 + 3)
        .unwrap();
    let row = mgr
        .outbox()
        .get(&queued[0].entry.outbox_id)
        .unwrap()
        .unwrap();
    assert_eq!(row.status, SlackOutboxStatus::Ambiguous);
}

#[test]
fn ambiguous_delivery_result_is_recorded_once_and_never_retried() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-amb", None);
    let started = mgr.start_connection("slack-amb", "mac-1", T0).unwrap();
    let seq = started.lease.unwrap().lease_seq;
    mgr.enqueue_reply(
        "slack-amb",
        "mac-1",
        seq,
        "reply-amb",
        sample_reply_address(),
        "Timed out mid-send",
        T0 + 1,
    )
    .unwrap();

    let calls = AtomicUsize::new(0);
    let deliver = |_: &goat2_contracts::SlackOutboxEntry| {
        calls.fetch_add(1, Ordering::SeqCst);
        SlackDeliveryResult::Ambiguous {
            message: "chat.postMessage timed out after the request was written".into(),
        }
    };
    let first = mgr
        .flush_outbox("slack-amb", "mac-1", seq, T0 + 2, 10, deliver)
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].status, SlackOutboxStatus::Ambiguous);

    // Long after any backoff window, nothing is due: the reply is not sent again.
    let later = mgr
        .flush_outbox("slack-amb", "mac-1", seq, T0 + 5_000, 10, deliver)
        .unwrap();
    assert!(later.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let cfg = mgr
        .get_connection("slack-amb", T0 + 5_000)
        .unwrap()
        .unwrap();
    assert_eq!(
        cfg.last_delivery_error.map(|e| e.code).as_deref(),
        Some("ambiguous")
    );
}

#[test]
fn own_bot_user_bot_id_and_app_id_messages_are_ignored_before_dedup() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-echo", None);
    let started = mgr.start_connection("slack-echo", "mac-1", T0).unwrap();
    let seq = started.lease.unwrap().lease_seq;
    mgr.auth()
        .link_user("slack-echo", "T01234567", "U_ALICE", "acct-alice", T0)
        .unwrap();

    let from_bot_user = SlackInboundEvent {
        user_id: "U0BOT".into(),
        ..linked_event("slack-echo", seq, "EvEcho1", "1700000100.000001")
    };
    let with_bot_id = SlackInboundEvent {
        bot_id: Some("B0OURS".into()),
        ..linked_event("slack-echo", seq, "EvEcho2", "1700000100.000002")
    };
    let with_app_id = SlackInboundEvent {
        app_id: Some("A0OURS".into()),
        ..linked_event("slack-echo", seq, "EvEcho3", "1700000100.000003")
    };
    for event in [from_bot_user, with_bot_id, with_app_id] {
        let outcome = mgr.admit_event(event.clone(), T0 + 10).unwrap();
        assert_eq!(outcome, SlackIngestOutcome::OwnMessage, "{event:?}");
        // Ignoring an echo records nothing: the same keys from a person would still be admitted.
        let as_person = SlackInboundEvent {
            user_id: "U_ALICE".into(),
            bot_id: None,
            app_id: None,
            ..event
        };
        assert!(matches!(
            mgr.admit_event(as_person, T0 + 11).unwrap(),
            SlackIngestOutcome::Accepted(_)
        ));
    }
}

#[test]
fn dedup_keys_are_recorded_only_when_the_host_commits_the_input() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-commit", None);
    let started = mgr.start_connection("slack-commit", "mac-1", T0).unwrap();
    let seq = started.lease.unwrap().lease_seq;
    mgr.auth()
        .link_user("slack-commit", "T01234567", "U_ALICE", "acct-alice", T0)
        .unwrap();
    let event = linked_event("slack-commit", seq, "EvCommit1", "1700000200.000001");

    // Admitted but not committed (the host failed to write the bot log): Slack's redelivery is
    // admitted again instead of being dropped as a duplicate.
    let SlackIngestOutcome::Accepted(first) = mgr.admit_event(event.clone(), T0 + 1).unwrap()
    else {
        panic!("expected Accepted");
    };
    let SlackIngestOutcome::Accepted(again) = mgr.admit_event(event.clone(), T0 + 2).unwrap()
    else {
        panic!("an uncommitted event must be admitted again on redelivery");
    };
    assert_eq!(first.dedup_keys, again.dedup_keys);

    mgr.commit_admitted(&again.dedup_keys, T0 + 3).unwrap();
    assert!(matches!(
        mgr.admit_event(event, T0 + 4).unwrap(),
        SlackIngestOutcome::Duplicate { .. }
    ));
}

#[test]
fn long_replies_are_split_at_3500_utf16_units_into_idempotent_rows() {
    let paragraph = format!("{}\n", "a".repeat(999));
    let text = format!("{}{}", paragraph.repeat(8), "😀".repeat(10));
    let chunks = chunk_slack_message(&text, 3_500);
    assert!(chunks.len() >= 3, "{} chunks", chunks.len());
    for chunk in &chunks {
        assert!(chunk.encode_utf16().count() <= 3_500);
    }
    assert_eq!(
        chunks.concat(),
        text,
        "chunking keeps every character in order"
    );

    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-chunk", None);
    let started = mgr.start_connection("slack-chunk", "mac-1", T0).unwrap();
    let seq = started.lease.unwrap().lease_seq;
    let address = ReplyAddress {
        thread_ts: Some("1700000000.000100".into()),
        ..sample_reply_address()
    };
    let rows = mgr
        .enqueue_reply(
            "slack-chunk",
            "mac-1",
            seq,
            "long-1",
            address.clone(),
            &text,
            T0 + 1,
        )
        .unwrap();
    assert_eq!(rows.len(), chunks.len());
    assert!(rows.iter().all(|r| r.created));
    let again = mgr
        .enqueue_reply(
            "slack-chunk",
            "mac-1",
            seq,
            "long-1",
            address,
            &text,
            T0 + 2,
        )
        .unwrap();
    assert!(
        again.iter().all(|r| !r.created),
        "re-enqueue is idempotent per chunk"
    );
}

/// Rows an older version cut elsewhere, queued right before an update: only what they lack is added.
#[test]
fn rows_cut_by_an_older_version_are_completed_without_a_repeat() {
    let plain = format!("a\n{}{}", "b".repeat(3_499), "c".repeat(3_499));
    let indented = format!("def f():\n    #{}\n    return 1", "x".repeat(3_486));
    for (text, queued) in [(&plain, 1), (&plain, 2), (&indented, 1)] {
        let (_dir, mgr) = new_test_manager();
        configure_ready_connection(&mgr, "slack-old", None);
        let started = mgr.start_connection("slack-old", "mac-1", T0).unwrap();
        let lease_seq = started.lease.unwrap().lease_seq;
        let parts = [("long", &text[..3_500]), ("long#1", &text[3_500..])];
        for (key, part) in parts.into_iter().take(queued) {
            let request = OutboxEnqueueRequest {
                connection_id: "slack-old".into(),
                idempotency_key: key.into(),
                lease_seq,
                reply_address: sample_reply_address(),
                text: part.to_owned(),
                max_attempts: None,
            };
            mgr.outbox().enqueue(request, T0).unwrap();
        }
        for _ in 0..2 {
            let address = sample_reply_address();
            let rows = mgr
                .enqueue_reply(
                    "slack-old",
                    "mac-1",
                    lease_seq,
                    "long",
                    address,
                    text,
                    T0 + 1,
                )
                .unwrap();
            let posted: String = rows.iter().map(|row| row.entry.text.as_str()).collect();
            assert_eq!(&posted, text, "{queued} rows were queued");
            let stored = mgr.outbox().list_by_connection("slack-old").unwrap();
            assert_eq!(stored.len(), rows.len());
        }
    }
}

#[test]
fn a_lease_lost_mid_batch_leaves_unsent_replies_pending_for_the_next_holder() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, "slack-batch", None);
    let started = mgr.start_connection("slack-batch", "mac-1", T0).unwrap();
    let lease = started.lease.unwrap();
    for (key, text) in [("r-1", "one"), ("r-2", "two"), ("r-3", "three")] {
        mgr.enqueue_reply(
            "slack-batch",
            "mac-1",
            lease.lease_seq,
            key,
            sample_reply_address(),
            text,
            T0 + 1,
        )
        .unwrap();
    }
    // The lease expires right after the first post: the batch stops there.
    let expired = lease.expires_at_ms.unwrap();
    let ticks = [T0 + 10, T0 + 11, expired, expired];
    let tick = AtomicUsize::new(0);
    let sent = AtomicUsize::new(0);
    let err = mgr.flush_outbox_with_clock(
        "slack-batch",
        "mac-1",
        lease.lease_seq,
        10,
        || ticks[tick.fetch_add(1, Ordering::SeqCst).min(ticks.len() - 1)],
        |_| {
            sent.fetch_add(1, Ordering::SeqCst);
            SlackDeliveryResult::Delivered {
                slack_message_ts: "1700000001.000001".into(),
            }
        },
    );
    assert!(err.is_err(), "the expired lease stops the batch");
    assert_eq!(sent.load(Ordering::SeqCst), 1);

    // The next holder: rows that never left stay pending and go out; nothing is ambiguous.
    let next = mgr
        .reconnect_connection("slack-batch", "mac-1", expired + 1)
        .unwrap();
    let rows = mgr.outbox().list_by_connection("slack-batch").unwrap();
    assert!(
        rows.iter()
            .all(|r| r.status != SlackOutboxStatus::Ambiguous),
        "{:?}",
        rows.iter().map(|r| r.status).collect::<Vec<_>>()
    );
    let flushed = mgr
        .flush_outbox(
            "slack-batch",
            "mac-1",
            next.lease.unwrap().lease_seq,
            expired + 2,
            10,
            |_| SlackDeliveryResult::Delivered {
                slack_message_ts: "1700000002.000001".into(),
            },
        )
        .unwrap();
    assert_eq!(flushed.len(), 2);
}

#[test]
fn permanent_delivery_error_code_redacts_dynamic_signing_secret_in_memory_and_sqlite() {
    use std::sync::Arc;

    use goat2_contracts::{BotId, SlackBotBinding, SlackChannelScope};

    use super::config_store::SlackConfigStore;
    use super::lease::InMemoryControlLeaseBackend;
    use super::tests_support::fake_token;
    use super::{SlackChannelManager, SlackConfigureRequest, SlackCredentialsUpdate};

    let (dir, mgr) = new_test_manager();
    let dynamic_signing_secret = ["sig", "vault", "9182736455", "leakcheck"].join("-");
    let conn_id = "slack-redact-code";

    mgr.configure_connection(
        SlackConfigureRequest {
            tool_opt_ins: None,
            connection_id: conn_id.into(),
            enabled: true,
            credentials: Some(SlackCredentialsUpdate {
                user_token: None,
                clear_user_token: false,
                app_token: Some(fake_token(
                    "xapp",
                    "1-A0123456789-9999999999999-abcdef1234567890",
                )),
                bot_token: Some(fake_token(
                    "xoxb",
                    "123456789012-1234567890123-SecretBotTokenVal",
                )),
                signing_secret: Some(dynamic_signing_secret.clone()),
                clear_credentials: false,
            }),
            team_id: Some("T01234567".into()),
            bot_user_id: Some("U0BOT".into()),
            auth_mode: None,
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

    let started = mgr.start_connection(conn_id, "mac-1", T0).unwrap();
    let seq = started.lease.unwrap().lease_seq;
    mgr.enqueue_reply(
        conn_id,
        "mac-1",
        seq,
        "reply-perm-redact",
        sample_reply_address(),
        "hello",
        T0 + 1,
    )
    .unwrap();

    let leaked_code = format!("invalid_auth:{dynamic_signing_secret}");
    let leaked_message = format!("slack rejected request with {dynamic_signing_secret}");
    let flushed = mgr
        .flush_outbox(conn_id, "mac-1", seq, T0 + 2, 10, |_| {
            SlackDeliveryResult::PermanentError {
                code: leaked_code.clone(),
                message: leaked_message.clone(),
            }
        })
        .unwrap();
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].status, SlackOutboxStatus::Failed);
    let outbox_err = flushed[0].last_error.as_deref().unwrap_or_default();
    assert!(
        !outbox_err.contains(&dynamic_signing_secret),
        "outbox last_error leaked signing secret: {outbox_err}"
    );

    let replacement = goat2_secret_redaction::replacement();

    // 1. In-memory connection view must have signing_secret redacted from last_delivery_error.code.
    let in_memory = mgr
        .get_connection(conn_id, T0 + 3)
        .unwrap()
        .expect("connection exists");
    let mem_code = in_memory
        .last_delivery_error
        .as_ref()
        .expect("last_delivery_error recorded")
        .code
        .as_str();
    assert!(
        !mem_code.contains(&dynamic_signing_secret),
        "in-memory last_delivery_error.code leaked signing secret: {mem_code}"
    );
    assert!(
        mem_code.contains(replacement),
        "in-memory last_delivery_error.code missing redaction marker: {mem_code}"
    );

    // 2. Persisted SQLite config store must also store only the redacted code.
    let sqlite_path = dir.path().join("channels/slack/state.sqlite");
    let store = SlackConfigStore::open(&sqlite_path).unwrap();
    let persisted = store
        .load_all()
        .unwrap()
        .into_iter()
        .find(|r| r.connection_id == conn_id)
        .expect("persisted connection row");
    let persisted_code = persisted
        .last_delivery_error
        .as_ref()
        .expect("persisted last_delivery_error")
        .code
        .as_str();
    assert!(
        !persisted_code.contains(&dynamic_signing_secret),
        "persisted SQLite last_delivery_error.code leaked signing secret: {persisted_code}"
    );
    assert!(
        persisted_code.contains(replacement),
        "persisted SQLite last_delivery_error.code missing redaction marker: {persisted_code}"
    );

    // 3. Reloading a fresh SlackChannelManager from disk preserves the redacted error.
    let reloaded = SlackChannelManager::open_at(
        dir.path().join("channels/slack"),
        dir.path().join("secrets"),
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    let reloaded_cfg = reloaded
        .get_connection(conn_id, T0 + 4)
        .unwrap()
        .expect("reloaded connection");
    let reloaded_code = reloaded_cfg
        .last_delivery_error
        .as_ref()
        .expect("reloaded last_delivery_error")
        .code
        .as_str();
    assert!(
        !reloaded_code.contains(&dynamic_signing_secret),
        "reloaded last_delivery_error.code leaked signing secret: {reloaded_code}"
    );
}

#[test]
fn admitted_root_mentions_keep_the_reply_root_even_on_legacy_inputs() {
    let (_dir, mgr) = new_test_manager();
    let id = "slack-root";
    configure_ready_connection(&mgr, id, None);
    let seq = mgr
        .start_connection(id, "mac-1", T0)
        .unwrap()
        .lease
        .unwrap()
        .lease_seq;
    mgr.auth()
        .link_user(id, "T01234567", "U_ALICE", "owner", T0)
        .unwrap();
    let ts = "1700000200.000001";
    let mut ev = linked_event(id, seq, "EvRoot", ts);
    for root in [None, Some("1700000100.000002")] {
        ev.thread_ts = root.map(str::to_owned);
        let SlackIngestOutcome::Accepted(mut accepted) =
            mgr.admit_event(ev.clone(), T0 + 1).unwrap()
        else {
            panic!("expected a Slack conversation");
        };
        let live = crate::slack_oauth::slack_agent_target(
            id,
            &ev,
            &crate::slack_bridge::conversation_of(&ev).1,
        );
        let target = super::tools::accepted_target(&accepted.input_source).unwrap();
        assert_eq!(target.thread_ts(), Some(root.unwrap_or(ts)));
        assert_eq!(target, live);
        if let goat2_contracts::InputSource::Slack { reply_address, .. } =
            &mut accepted.input_source
        {
            assert_eq!(reply_address.thread_ts.as_deref(), live.thread_ts());
            reply_address.thread_ts = root.map(str::to_owned);
        }
        assert_eq!(
            super::tools::accepted_target(&accepted.input_source),
            Some(live)
        );
    }
}
