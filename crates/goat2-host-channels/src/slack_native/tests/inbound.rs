//! Socket Mode: connect, ACK only after the host commits, redelivery, dedup, routing, agent
//! signals, reconnects, lease fencing and shutdown.

use std::time::Duration;

use serde_json::json;

use super::mock::{APP_TOKEN, Answer, BOT_TOKEN, Harness, dm, events_api};
use crate::slack_transport::{SlackBridgeEvent, SlackTransport, SlackTransportError};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_test_checks_both_tokens_and_refuses_without_echoing_them() {
    let mut h = Harness::new().await;
    let ok = h
        .ok(
            "slack/auth_test",
            json!({ "appToken": APP_TOKEN, "botToken": BOT_TOKEN }),
        )
        .await;
    assert_eq!(
        ok,
        json!({ "teamId": "T0123", "botUserId": "U0BOT", "teamName": "Acme", "botId": "B0BOT" })
    );
    let auth = h.mock.calls("auth.test");
    assert_eq!(
        auth[0].auth.as_deref(),
        Some(format!("Bearer {BOT_TOKEN}").as_str())
    );
    let open = h.mock.calls("apps.connections.open");
    assert_eq!(
        open[0].auth.as_deref(),
        Some(format!("Bearer {APP_TOKEN}").as_str())
    );

    h.mock.answer(
        "auth.test",
        Answer::json(json!({ "ok": false, "error": "invalid_auth" })),
    );
    let refused = h
        .req(
            "slack/auth_test",
            json!({ "appToken": APP_TOKEN, "botToken": BOT_TOKEN }),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, SlackTransportError::Refused(ref m) if m == "auth.test failed: invalid_auth"),
        "{refused:?}"
    );
    let missing = h
        .req("slack/auth_test", json!({ "botToken": BOT_TOKEN }))
        .await
        .unwrap_err();
    assert!(
        matches!(missing, SlackTransportError::Failed { ref code, ref message } if code == "bad_request" && message == "appToken must be a non-empty string"),
        "{missing:?}"
    );
    h.assert_no_secret();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dm_is_acked_only_after_the_host_commits_it() {
    let mut h = Harness::new().await;
    let started = h.start(json!({})).await;
    assert_eq!(started["state"], "connecting");
    assert_eq!(started["leaseKey"], "slack.socket/slack-main");

    h.mock.push(events_api(
        "env-1",
        "Ev0001",
        dm("hello <@U0BOT>", "1700000001.000100"),
    ));
    let (handoff, envelope) = h.inbound().await;
    assert_eq!(envelope["connectionId"], "slack-main");
    assert_eq!(envelope["leaseSeq"], 1);
    assert_eq!(envelope["envelopeId"], "env-1");
    assert_eq!(envelope["surface"], "dm");
    assert_eq!(envelope["isDirectMessage"], true);
    assert_eq!(envelope["text"], "hello");
    assert_eq!(envelope["rawText"], "hello <@U0BOT>");
    assert_eq!(
        envelope["replyAddress"],
        json!({ "channelId": "D0DM", "teamId": "T0123" })
    );
    assert_eq!(envelope["dedup"]["dedupeKey"], "T0123:Ev0001");
    assert_eq!(
        envelope["dedup"]["conversationKey"],
        "T0123:D0DM:1700000001.000100"
    );
    assert_eq!(envelope["dedup"]["clientMsgId"], "cm-1");
    assert!(
        envelope["receivedAt"]
            .as_str()
            .is_some_and(|t| t.ends_with('Z'))
    );

    let settled = h
        .ok(
            "slack/inbound_result",
            json!({ "handoffId": handoff, "ok": true }),
        )
        .await;
    assert_eq!(settled, json!({ "settled": true }));
    assert_eq!(h.mock.next_ack().await, json!({ "envelope_id": "env-1" }));
    let again = h
        .ok(
            "slack/inbound_result",
            json!({ "handoffId": handoff, "ok": true }),
        )
        .await;
    assert_eq!(again, json!({ "settled": false }));
    // Slack redelivers an envelope it saw ACKed late: ACKed again, never handed off twice.
    h.mock.push(events_api(
        "env-1",
        "Ev0001",
        dm("hello <@U0BOT>", "1700000001.000100"),
    ));
    assert_eq!(h.mock.next_ack().await, json!({ "envelope_id": "env-1" }));
    // The next message proves nothing else was handed off in between.
    h.mock.push(events_api(
        "env-2",
        "Ev0002",
        dm("next", "1700000002.000100"),
    ));
    let (_, next) = h.inbound().await;
    assert_eq!(next["envelopeId"], "env-2");
    h.assert_no_secret();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_late_handoff_leaves_the_envelope_unacked_for_redelivery() {
    let mut h = Harness::with_handoff(Duration::from_millis(400)).await;
    h.start(json!({})).await;
    let envelope = events_api("env-9", "Ev0009", dm("do it", "1700000009.000100"));

    h.mock.push(envelope.clone());
    let (handoff, _) = h.inbound().await;
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": handoff, "ok": false, "reason": "store busy" }),
    )
    .await;
    let failed = h.sidecar("error").await;
    assert_eq!(failed["code"], "inbound_handoff_failed");
    assert_eq!(
        failed["message"],
        "host did not commit the Slack message: store busy"
    );

    h.mock.push(envelope.clone());
    let (late, _) = h.inbound().await;
    assert_ne!(late, handoff, "a redelivery is a new handoff");
    let timed_out = h.sidecar("error").await;
    assert_eq!(
        timed_out["message"],
        "Slack inbound handoff timed out after 400ms"
    );
    let stale = h
        .ok(
            "slack/inbound_result",
            json!({ "handoffId": late, "ok": true }),
        )
        .await;
    assert_eq!(
        stale,
        json!({ "settled": false }),
        "a late answer settles nothing"
    );
    h.mock.no_ack_within(Duration::from_millis(50)).await;

    h.mock.push(envelope);
    let (third, _) = h.inbound().await;
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": third, "ok": true }),
    )
    .await;
    assert_eq!(h.mock.next_ack().await, json!({ "envelope_id": "env-9" }));
}

/// Slack redelivers an envelope that is not ACKed within 3 s, so however long the host's handoff
/// is configured to wait, the ACK-or-redeliver decision comes inside that window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_handoff_never_holds_the_ack_past_slacks_window() {
    let mut h = Harness::with_handoff(Duration::from_secs(10)).await;
    h.start(json!({})).await;
    let envelope = events_api("env-10", "Ev0010", dm("slow", "1700000010.000100"));

    h.mock.push(envelope.clone());
    let (slow, _) = h.inbound().await;
    let timed_out = h.sidecar("error").await;
    assert_eq!(timed_out["code"], "inbound_handoff_failed");
    assert_eq!(
        timed_out["message"],
        "Slack inbound handoff timed out after 2500ms"
    );
    let stale = h
        .ok(
            "slack/inbound_result",
            json!({ "handoffId": slow, "ok": true }),
        )
        .await;
    assert_eq!(stale, json!({ "settled": false }));
    h.mock.no_ack_within(Duration::from_millis(50)).await;

    // The redelivery is handed off once more (the host's message key makes it the same input) and
    // ACKed once committed.
    h.mock.push(envelope);
    let (again, _) = h.inbound().await;
    assert_ne!(again, slow);
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": again, "ok": true }),
    )
    .await;
    assert_eq!(h.mock.next_ack().await, json!({ "envelope_id": "env-10" }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_messages_route_by_mention_tracking_and_scope() {
    let mut h = Harness::new().await;
    h.start(json!({ "channelScope": "listed", "allowedChannelIds": ["C0OPEN"] }))
        .await;
    let channel = |channel: &str, text: &str, ts: &str, thread: Option<&str>| {
        let mut event = json!({ "type": "message", "channel": channel, "channel_type": "channel",
            "user": "U0ALICE", "text": text, "ts": ts });
        if let Some(thread) = thread {
            event["thread_ts"] = json!(thread);
        }
        event
    };
    // Not listed, untracked, or the bot itself: ACKed at once, never handed off.
    h.mock.push(events_api(
        "e1",
        "Ev0101",
        channel("C0SHUT", "hi", "1.000001", None),
    ));
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e1");
    h.mock.push(events_api(
        "e2",
        "Ev0102",
        channel("C0OPEN", "chatter", "1.000002", None),
    ));
    let (id, envelope) = h.inbound().await;
    assert_eq!(envelope["appEventKind"], "message");
    assert_eq!(envelope["surface"], "channel");
    assert_eq!(envelope["text"], "chatter");
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": id, "ok": true }),
    )
    .await;
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e2");
    let mut own = channel("C0OPEN", "my reply", "1.000003", None);
    own["user"] = json!("U0BOT");
    h.mock.push(events_api("e3", "Ev0103", own));
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e3");
    let mut bot_message = channel("C0OPEN", "bot echo", "1.0000031", None);
    bot_message["bot_id"] = json!("B0BOT");
    h.mock.push(events_api("e3b", "Ev01031", bot_message));
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e3b");
    let mut external = channel("C0OPEN", "external", "1.0000032", None);
    external["source_team"] = json!("T0OTHER");
    h.mock.push(events_api("e3e", "Ev01032", external));
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e3e");
    let mention = json!({ "type": "app_mention", "channel": "C0OPEN", "user": "U0ALICE",
        "text": "<@U0BOT> build it", "ts": "1.000004" });
    h.mock.push(events_api("e4", "Ev0104", mention));
    let (id, envelope) = h.inbound().await;
    assert_eq!(envelope["surface"], "mention");
    assert_eq!(envelope["text"], "build it");
    assert!(envelope.get("appEventKind").is_none());
    assert_eq!(envelope["replyAddress"]["threadTs"], "1.000004");
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": id, "ok": true }),
    )
    .await;
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e4");
    let reaction = json!({"type":"reaction_added","user":"U0ALICE","reaction":"thumbsup",
        "item":{"type":"message","channel":"C0OPEN","ts":"1.000004"}});
    h.mock.push(events_api("e4r", "Ev0104R", reaction));
    let (id, envelope) = h.inbound().await;
    assert_eq!(envelope["appEventKind"], "reaction_added");
    assert_eq!(envelope["reaction"], "thumbsup");
    assert_eq!(envelope["itemChannel"], "C0OPEN");
    assert_eq!(envelope["itemTs"], "1.000004");
    assert_eq!(envelope["dedup"]["userId"], "U0ALICE");
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": id, "ok": true }),
    )
    .await;
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e4r");

    let tracked = h
        .ok(
            "slack/track",
            json!({ "connectionId": "slack-main", "conversationKeys": ["T0123:C0OPEN:1.000004"] }),
        )
        .await;
    assert_eq!(tracked, json!({ "tracked": 1 }));
    h.mock.push(events_api(
        "e5",
        "Ev0105",
        channel("C0OPEN", "and tests", "1.000005", Some("1.000004")),
    ));
    let (id, envelope) = h.inbound().await;
    assert_eq!(envelope["surface"], "thread");
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": id, "ok": true }),
    )
    .await;
    assert_eq!(h.mock.next_ack().await["envelope_id"], "e5");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_signals_and_clicks_are_acked_first_and_deduplicated() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let stopped = json!({ "type": "agent_session_stopped", "channel": "D0DM", "user": "U0ALICE",
        "thread_ts": "1.000001", "streaming_message_ts": ["1.000002", "bad"] });
    h.mock.push(events_api("s1", "Ev0201", stopped.clone()));
    assert_eq!(h.mock.next_ack().await["envelope_id"], "s1");
    let event = h.sidecar("agent_session_stopped").await;
    assert_eq!(event["connectionId"], "slack-main");
    assert_eq!(event["leaseSeq"], 1);
    assert_eq!(event["streamingMessageTs"], json!(["1.000002"]));
    // A Slack retry carries a new envelope id but the same event id: ACKed, not emitted again.
    h.mock.push(events_api("s2", "Ev0201", stopped));
    assert_eq!(h.mock.next_ack().await["envelope_id"], "s2");

    let click = json!({ "type": "interactive", "envelope_id": "i1", "payload": {
        "type": "block_actions", "trigger_id": "trig-1",
        "team": { "id": "T0123" }, "user": { "id": "U0ALICE", "team_id": "T0123" },
        "channel": { "id": "C0OPEN" }, "message": { "ts": "1.000010", "thread_ts": "1.000001" },
        "actions": [{ "action_id": "goat.approve", "value": "req-1", "block_id": "b1", "action_ts": "1.000011" }],
    }});
    h.mock.push(click.clone());
    assert_eq!(h.mock.next_ack().await["envelope_id"], "i1");
    let interaction = h.sidecar("interaction").await;
    assert_eq!(interaction["envelopeId"], "i1");
    assert_eq!(interaction["actionId"], "goat.approve");
    assert_eq!(interaction["value"], "req-1");
    assert_eq!(interaction["threadTs"], "1.000001");
    h.mock.push(click);
    assert_eq!(h.mock.next_ack().await["envelope_id"], "i1");

    let opened = json!({ "type": "app_home_opened", "tab": "messages", "channel": "D0DM", "user": "U0ALICE" });
    h.mock.push(events_api("s3", "Ev0203", opened));
    assert_eq!(h.mock.next_ack().await["envelope_id"], "s3");
    let surface = h.sidecar("surface_opened").await;
    assert_eq!(surface["surface"], "agent_messages_tab");
    // The duplicate click above emitted nothing: the next interaction-free event is the surface.

    let revoked = json!({ "type": "tokens_revoked", "tokens": { "bot": ["U0BOT"] } });
    h.mock.push(events_api("s4", "Ev0204", revoked));
    let revocation = h.sidecar("revocation").await;
    assert_eq!(
        revocation,
        json!({ "type": "revocation", "connectionId": "slack-main",
        "kind": "tokens_revoked", "eventTime": 1_700_000_000 })
    );
    assert_eq!(h.mock.next_ack().await["envelope_id"], "s4");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_reconnects_a_dropped_socket_backs_off_and_link_disabled_halts() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    h.mock
        .push(json!({ "type": "disconnect", "reason": "refresh_requested" }));
    let notice = h.sidecar("disconnect_notice").await;
    assert_eq!(notice["reconnecting"], true);
    h.mock.wait_sockets(2).await;
    assert_eq!(h.mock.calls("apps.connections.open").len(), 2);
    h.mock.push(json!({ "type": "hello" }));
    let connected = h.status("connected").await;
    assert_eq!(connected["reconnectAttempt"], 0);

    h.mock.drop_socket();
    let reconnecting = h.status("reconnecting").await;
    assert_eq!(reconnecting["reconnectAttempt"], 1);
    assert_eq!(reconnecting["disconnectedReason"], "code_1005");
    h.mock.wait_sockets(3).await;
    h.mock.push(json!({ "type": "hello" }));
    h.status("connected").await;

    h.mock
        .push(json!({ "type": "disconnect", "reason": "link_disabled" }));
    let halted = h.sidecar("error").await;
    assert_eq!(halted["code"], "link_disabled");
    assert_eq!(halted["retryable"], false);
    let status = h.status("error").await;
    assert_eq!(status["lastError"], "link_disabled");
    let now = h
        .ok("slack/status", json!({ "connectionId": "slack-main" }))
        .await;
    assert_eq!(now["state"], "error");
    assert_eq!(
        h.mock.calls("apps.connections.open").len(),
        3,
        "no reconnect after link_disabled"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_app_token_stops_reconnecting() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    h.mock.answer(
        "apps.connections.open",
        Answer::json(json!({ "ok": false, "error": "invalid_auth" })),
    );
    h.mock.drop_socket();
    let failed = h.sidecar("error").await;
    assert_eq!(failed["code"], "invalid_auth");
    assert_eq!(failed["retryable"], false);
    assert_eq!(
        failed["message"],
        "apps.connections.open rejected: invalid_auth"
    );
    h.status("error").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_start_is_refused_and_leaves_nothing_running() {
    let mut h = Harness::new().await;
    h.mock.answer(
        "apps.connections.open",
        Answer::json(json!({ "ok": true, "url": "wss://evil.example.com/link" })),
    );
    let refused = h
        .req(
            "slack/start",
            json!({ "connectionId": "slack-main", "appToken": APP_TOKEN,
            "botToken": BOT_TOKEN, "botUserId": "U0BOT", "teamId": "T0123", "leaseSeq": 1 }),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, SlackTransportError::Refused(ref m) if m.contains("disallowed Socket Mode URL")),
        "{refused:?}"
    );
    h.status("stopped").await;
    let gone = h
        .req("slack/status", json!({ "connectionId": "slack-main" }))
        .await
        .unwrap_err();
    assert!(matches!(gone, SlackTransportError::Unavailable(ref m) if m.contains("not running")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lease_fence_advances_expires_and_refuses_stale_calls() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let lease = |seq: u64, expires: Option<u64>| {
        let mut p = json!({ "connectionId": "slack-main", "leaseSeq": seq });
        if let Some(at) = expires {
            p["expiresAtMs"] = json!(at);
        }
        p
    };
    assert_eq!(
        h.ok("slack/lease", lease(2, None)).await,
        json!({ "accepted": true })
    );
    let updated = h.sidecar("lease_updated").await;
    assert_eq!(updated["previousSeq"], 1);
    assert_eq!(updated["lease"]["leaseSeq"], 2);
    assert_eq!(
        h.ok("slack/lease", lease(1, None)).await,
        json!({ "accepted": false })
    );

    let stale = h
        .req(
            "slack/react",
            json!({ "connectionId": "slack-main", "leaseSeq": 1, "action": "add",
            "channelId": "C0OPEN", "timestamp": "1.000001", "name": "eyes" }),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(stale, SlackTransportError::Refused(ref m) if m == "Stale Slack lease sequence 1 (active=2)"),
        "{stale:?}"
    );
    assert!(
        h.mock.calls("reactions.add").is_empty(),
        "a stale lease never reaches Slack"
    );

    let soon = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap() + 300;
    assert_eq!(
        h.ok("slack/lease", lease(2, Some(soon))).await,
        json!({ "accepted": true })
    );
    let lost = h.sidecar("lease_lost").await;
    assert_eq!(lost["reason"], "lease_expired");
    assert_eq!(lost["leaseSeq"], 2);
    let post = h
        .ok(
            "slack/post",
            json!({ "connectionId": "slack-main", "leaseSeq": 2,
            "replyAddress": { "channelId": "D0DM" }, "text": "late" }),
        )
        .await;
    assert_eq!(
        post["outcome"], "retryable",
        "never sent after the lease expired"
    );
    assert!(h.mock.calls("chat.postMessage").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_and_close_end_connections_and_the_runtime() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let stopped = h
        .ok(
            "slack/stop",
            json!({ "connectionId": "slack-main", "reason": "owner paused" }),
        )
        .await;
    assert_eq!(stopped, json!({ "stopped": true }));
    let status = h.status("stopped").await;
    assert_eq!(status["disconnectedReason"], "owner paused");
    assert_eq!(
        h.ok("slack/stop", json!({ "connectionId": "slack-main" }))
            .await,
        json!({ "stopped": false })
    );
    let unknown = h.req("slack/nope", json!({})).await.unwrap_err();
    assert!(
        matches!(unknown, SlackTransportError::Failed { ref code, ref message } if code == "bad_request" && message == "unknown Slack method slack/nope")
    );
    h.transport.close().await;
    let exited = h
        .event(|e| matches!(e, SlackBridgeEvent::Exited { .. }).then_some(()))
        .await;
    assert_eq!(exited, ());
    let after = h
        .req("slack/stop", json!({ "connectionId": "x" }))
        .await
        .unwrap_err();
    assert!(
        matches!(after, SlackTransportError::NotSent(_)),
        "{after:?}"
    );
    h.assert_no_secret();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_duplicate_delivered_during_a_handoff_is_never_handed_off_twice() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    for round in 0..20 {
        let id = format!("dup-{round}");
        let envelope = events_api(
            &id,
            &format!("Ev{round:04}D"),
            dm("same", &format!("1700000100.{round:06}")),
        );
        // Slack retries an envelope it has no ACK for: both copies race on the runtime's threads.
        h.mock.push(envelope.clone());
        h.mock.push(envelope);
        let (handoff, first) = h.inbound().await;
        assert_eq!(first["envelopeId"], id.as_str());
        h.ok(
            "slack/inbound_result",
            json!({ "handoffId": handoff, "ok": true }),
        )
        .await;
    }
    // The next handoff is the next message: no copy of a duplicate was handed off twice. (A copy
    // that arrives after the commit is ACKed again, as Slack expects; one that arrives during the
    // handoff is left for redelivery.)
    h.mock.push(events_api(
        "after",
        "Ev9999",
        dm("after", "1700000200.000001"),
    ));
    let (handoff, next) = h.inbound().await;
    assert_eq!(next["envelopeId"], "after");
    h.ok(
        "slack/inbound_result",
        json!({ "handoffId": handoff, "ok": true }),
    )
    .await;
    let mut acked = std::collections::BTreeMap::<String, u32>::new();
    loop {
        let ack = h.mock.next_ack().await;
        let id = ack["envelope_id"].as_str().unwrap_or_default().to_owned();
        if id == "after" {
            break;
        }
        *acked.entry(id).or_default() += 1;
    }
    for round in 0..20 {
        let count = acked.get(&format!("dup-{round}")).copied().unwrap_or(0);
        assert!((1..=2).contains(&count), "dup-{round} ACKed {count} times");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_test_reports_scopes_from_header() {
    let mut h = Harness::new().await;
    h.mock.answer(
        "auth.test",
        Answer::json(json!({"ok":true,"team_id":"T0123","user_id":"U0BOT"}))
            .header("x-oauth-scopes", "chat:write, channels:read"),
    );
    let result = h
        .ok(
            "slack/auth_test",
            json!({"appToken":APP_TOKEN,"botToken":BOT_TOKEN}),
        )
        .await;
    assert_eq!(
        result["grantedScopes"],
        json!(["chat:write", "channels:read"])
    );
}
