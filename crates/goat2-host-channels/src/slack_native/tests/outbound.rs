//! Outbound Web API: outbox posts (markdown block, fallback, chunks, partial and permanent
//! failures, 429 retry), agent status with the reaction fallback, streams, reactions, updates,
//! the channel list and the manifest.

use serde_json::{Value, json};

use super::mock::{Answer, BOT_TOKEN, Harness};
use crate::slack_transport::SlackTransportError;

fn post(text: &str, extra: Value) -> Value {
    let mut params = json!({ "connectionId": "slack-main", "leaseSeq": 1,
        "replyAddress": { "channelId": "C0OPEN", "threadTs": "1700000001.000100", "teamId": "T0123" },
        "text": text });
    if let (Some(target), Some(more)) = (params.as_object_mut(), extra.as_object()) {
        target.extend(more.clone());
    }
    params
}

fn leased(extra: Value) -> Value {
    let mut params = json!({ "connectionId": "slack-main", "leaseSeq": 1 });
    if let (Some(target), Some(more)) = (params.as_object_mut(), extra.as_object()) {
        target.extend(more.clone());
    }
    params
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outbox_post_goes_out_as_a_markdown_block_with_a_mrkdwn_fallback_text() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let answer = h
        .ok(
            "slack/post",
            post(
                "**done** see [PR](https://x.io/1)",
                json!({ "useMarkdownBlock": true,
            "username": "Builder", "iconUrl": "https://goat.example/icon.png" }),
            ),
        )
        .await;
    assert_eq!(
        answer,
        json!({ "outcome": "delivered", "ts": "1700000000.000100", "format": "markdown_block" })
    );
    let sent = &h.mock.calls("chat.postMessage")[0];
    assert_eq!(
        sent.auth.as_deref(),
        Some(format!("Bearer {BOT_TOKEN}").as_str())
    );
    assert_eq!(
        sent.body["blocks"],
        json!([{ "type": "markdown", "text": "**done** see [PR](https://x.io/1)" }])
    );
    assert_eq!(sent.body["text"], "*done* see <https://x.io/1|PR>");
    assert_eq!(sent.body["thread_ts"], "1700000001.000100");
    assert_eq!(sent.body["unfurl_links"], false);
    assert_eq!(sent.body["username"], "Builder");
    assert_eq!(sent.body["icon_url"], "https://goat.example/icon.png");

    h.mock.answer(
        "chat.postMessage",
        Answer::json(json!({ "ok": false, "error": "invalid_blocks" })),
    );
    let fallback = h
        .ok(
            "slack/post",
            post("**again**", json!({ "useMarkdownBlock": true })),
        )
        .await;
    assert_eq!(
        fallback,
        json!({ "outcome": "delivered", "ts": "1700000000.000100", "format": "mrkdwn", "markdownFallback": "invalid_blocks" })
    );
    let calls = h.mock.calls("chat.postMessage");
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[2].body["text"], "*again*");
    assert!(calls[2].body.get("blocks").is_none());

    let plain = h.ok("slack/post", post("plain", json!({}))).await;
    assert_eq!(
        plain,
        json!({ "outcome": "delivered", "ts": "1700000000.000100" })
    );
    let bad = h
        .req(
            "slack/post",
            post("x", json!({ "iconUrl": "http://insecure" })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(bad, SlackTransportError::Failed { ref code, .. } if code == "bad_request"),
        "{bad:?}"
    );
    let blank = h
        .req("slack/post", post("  ", json!({})))
        .await
        .unwrap_err();
    assert!(
        matches!(blank, SlackTransportError::Failed { ref message, .. } if message == "text must be non-empty")
    );
    h.assert_no_secret();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn long_replies_are_chunked_and_failures_are_classified_for_the_outbox() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let long = "word ".repeat(1_600);
    let chunked = h.ok("slack/post", post(&long, json!({}))).await;
    assert_eq!(chunked["outcome"], "delivered");
    let calls = h.mock.calls("chat.postMessage");
    assert_eq!(calls.len(), 3, "8000 characters in 3500-character chunks");
    for call in &calls {
        let text = call.body["text"].as_str().unwrap();
        assert!(text.encode_utf16().count() <= 3_500);
    }

    h.mock.answer(
        "chat.postMessage",
        Answer::json(json!({ "ok": true, "ts": "1.000001" })),
    );
    h.mock.answer(
        "chat.postMessage",
        Answer::status(500, json!({ "ok": false })),
    );
    let partial = h.ok("slack/post", post(&long, json!({}))).await;
    assert_eq!(partial["outcome"], "ambiguous");
    assert!(
        partial["message"]
            .as_str()
            .unwrap()
            .starts_with("only 1 of the message chunks reached Slack")
    );

    h.mock.answer(
        "chat.postMessage",
        Answer::json(json!({ "ok": false, "error": "channel_not_found" })),
    );
    let permanent = h.ok("slack/post", post("hi", json!({}))).await;
    assert_eq!(permanent["outcome"], "permanent");
    assert_eq!(permanent["code"], "channel_not_found");

    h.mock.answer(
        "chat.postMessage",
        Answer::status(429, json!({})).header("retry-after", "0"),
    );
    let retried = h.ok("slack/post", post("after a pause", json!({}))).await;
    assert_eq!(
        retried["outcome"], "delivered",
        "a 429 is retried after Retry-After"
    );

    h.mock.answer(
        "chat.postMessage",
        Answer::status(503, json!({ "ok": false })),
    );
    let unknown = h.ok("slack/post", post("maybe", json!({}))).await;
    assert_eq!(
        unknown["outcome"], "ambiguous",
        "a 5xx after the request left is never resent"
    );

    let before = h.mock.calls("chat.postMessage").len();
    let stale = h
        .ok("slack/post", post("old lease", json!({ "leaseSeq": 7 })))
        .await;
    assert_eq!(stale["outcome"], "retryable");
    assert_eq!(
        h.mock.calls("chat.postMessage").len(),
        before,
        "nothing was sent"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_falls_back_to_a_reaction_where_the_agent_method_is_unavailable() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let agent = h
        .ok(
            "slack/set_status",
            leased(json!({ "mode": "agent", "channelId": "D0DM",
            "threadTs": "1.000001", "status": "processing", "title": "Fix the build" })),
        )
        .await;
    assert_eq!(agent, json!({ "via": "agents.sessions.setStatus" }));
    let sent = &h.mock.calls("agents.sessions.setStatus")[0];
    assert_eq!(sent.body["channel_id"], "D0DM");
    assert_eq!(sent.body["status"], "processing");

    h.mock.answer(
        "assistant.threads.setStatus",
        Answer::json(json!({ "ok": false, "error": "not_allowed" })),
    );
    let fallback = h
        .ok(
            "slack/set_status",
            leased(json!({ "mode": "assistant", "channelId": "C0OPEN",
            "threadTs": "1.000001", "status": "is thinking…", "loadingMessages": ["Reading"],
            "fallbackReaction": { "timestamp": "1.000002" } })),
        )
        .await;
    assert_eq!(
        fallback,
        json!({ "via": "reactions.add", "changed": true, "nativeError": "not_allowed" })
    );
    assert_eq!(h.mock.calls("reactions.add")[0].body["name"], "eyes");

    let no_thread = h
        .req(
            "slack/set_status",
            leased(json!({ "mode": "assistant", "channelId": "C0OPEN", "status": "x" })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(no_thread, SlackTransportError::Failed { ref code, .. } if code == "bad_request")
    );
    let bad_status = h
        .req(
            "slack/set_status",
            leased(json!({ "mode": "agent", "channelId": "D0DM", "status": "dancing" })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(bad_status, SlackTransportError::Failed { ref message, .. } if message == "status must be one of processing, active, suspended, closed")
    );

    h.mock.answer(
        "reactions.add",
        Answer::json(json!({ "ok": false, "error": "already_reacted" })),
    );
    let again = h
        .ok("slack/react", leased(json!({ "action": "add", "channelId": "C0OPEN", "timestamp": "1.000002", "name": ":eyes:" })))
        .await;
    assert_eq!(again, json!({ "changed": false }));
    h.mock.answer(
        "agents.sessions.rename",
        Answer::json(json!({ "ok": false, "error": "unknown_method" })),
    );
    let renamed = h
        .ok(
            "slack/rename_session",
            leased(json!({ "channelId": "D0DM", "threadTs": "1.000001", "title": "Build fix" })),
        )
        .await;
    assert_eq!(renamed, json!({ "via": "assistant.threads.setTitle" }));
    let prompts = h
        .ok(
            "slack/set_suggested_prompts",
            leased(json!({ "channelId": "D0DM",
            "prompts": [{ "title": "Status", "message": "What is running?" }] })),
        )
        .await;
    assert_eq!(prompts, json!({ "ok": true }));
    let updated = h
        .ok(
            "slack/update_message",
            leased(json!({ "channelId": "C0OPEN", "ts": "1.000003", "text": "Approved" })),
        )
        .await;
    assert_eq!(updated, json!({ "channelId": "C0OPEN", "ts": "1.000003" }));
    h.mock.answer(
        "chat.update",
        Answer::json(json!({ "ok": false, "error": "message_not_found" })),
    );
    let missing = h
        .req(
            "slack/update_message",
            leased(json!({ "channelId": "C0OPEN", "ts": "1.000003", "text": "x" })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(missing, SlackTransportError::Slack { ref slack_error, .. } if slack_error == "message_not_found"),
        "{missing:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_streams_keep_their_mode_and_report_expiry() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let started = h
        .ok(
            "slack/stream_start",
            leased(json!({ "channelId": "D0DM", "threadTs": "1.000001",
            "markdownText": "Working" })),
        )
        .await;
    assert_eq!(started["channelId"], "D0DM");
    assert_eq!(started["ts"], "1700000000.000200");
    let expires = started["expiresAtMs"].as_u64().unwrap();
    let ts = "1700000000.000200";
    let mismatch = h
        .req(
            "slack/stream_append",
            leased(json!({ "channelId": "D0DM", "ts": ts,
            "chunks": [{ "type": "task_update", "id": "t1" }] })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(mismatch, SlackTransportError::Failed { ref message, .. } if message == "this stream carries markdownText only"),
        "{mismatch:?}"
    );
    let appended = h
        .ok(
            "slack/stream_append",
            leased(json!({ "channelId": "D0DM", "ts": ts, "markdownText": " more\n" })),
        )
        .await;
    assert_eq!(appended, json!({ "ok": true, "expiresAtMs": expires }));
    assert_eq!(
        h.mock.calls("chat.appendStream")[0].body["markdown_text"],
        " more\n"
    );
    let stopped = h
        .ok(
            "slack/stream_stop",
            leased(json!({ "channelId": "D0DM", "ts": ts, "sessionStatus": "active" })),
        )
        .await;
    assert_eq!(stopped, json!({ "ok": true, "expired": false }));
    assert_eq!(
        h.mock.calls("chat.stopStream")[0].body["session_status"],
        "active"
    );

    let no_recipient = h
        .req(
            "slack/stream_start",
            leased(json!({ "channelId": "C0OPEN", "threadTs": "1.000001" })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(no_recipient, SlackTransportError::Failed { ref code, .. } if code == "bad_request")
    );
    let both = h
        .req(
            "slack/stream_append",
            leased(json!({ "channelId": "D0DM", "ts": ts, "markdownText": "a", "chunks": [] })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(both, SlackTransportError::Failed { ref message, .. } if message == "send markdownText or chunks, never both")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_list_with_a_settings_token_and_through_a_connection() {
    let mut h = Harness::new().await;
    h.mock.answer(
        "conversations.list",
        Answer::json(json!({ "ok": true,
        "channels": [{ "id": "C0A", "name": "general", "is_member": true },
                     { "id": "bad id" }, { "id": "C0B", "name": "secret", "is_private": true }],
        "response_metadata": { "next_cursor": "page2" } })),
    );
    h.mock.answer(
        "conversations.list",
        Answer::json(json!({ "ok": true,
        "channels": [{ "id": "C0A", "name": "general" }, { "id": "C0C" }],
        "response_metadata": { "next_cursor": "" } })),
    );
    let listed = h
        .ok("slack/list_channels", json!({ "botToken": BOT_TOKEN }))
        .await;
    assert_eq!(
        listed,
        json!({ "truncated": false, "channels": [
            { "id": "C0A", "name": "general", "isPrivate": false, "isMember": true },
            { "id": "C0B", "name": "secret", "isPrivate": true, "isMember": false },
            { "id": "C0C", "name": "C0C", "isPrivate": false, "isMember": false },
        ]})
    );
    let calls = h.mock.calls("conversations.list");
    assert_eq!(calls[0].body["types"], "public_channel,private_channel");
    assert_eq!(calls[0].body["limit"], "200");
    assert_eq!(calls[1].body["cursor"], "page2");

    h.start(json!({})).await;
    let through = h.ok("slack/list_channels", leased(json!({}))).await;
    assert_eq!(through["truncated"], false);
    let not_running = h
        .req(
            "slack/list_channels",
            json!({ "connectionId": "other", "leaseSeq": 1 }),
        )
        .await
        .unwrap_err();
    assert!(matches!(not_running, SlackTransportError::Unavailable(_)));
    h.assert_no_secret();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_manifest_answers_json_yaml_and_a_deep_link() {
    let mut h = Harness::new().await;
    let answer = h
        .ok(
            "slack/manifest",
            json!({ "appName": "GOAT", "profile": "minimal" }),
        )
        .await;
    assert_eq!(answer["manifest"]["display_information"]["name"], "GOAT");
    assert!(answer["manifest"]["features"].get("agent_view").is_none());
    assert!(
        answer["yaml"]
            .as_str()
            .unwrap()
            .starts_with("_metadata:\n  major_version: 1\n")
    );
    assert!(
        answer["deepLink"]
            .as_str()
            .unwrap()
            .starts_with("https://api.slack.com/apps?new_app=1&manifest_json=%7B%22_metadata%22")
    );
    let bad = h
        .req("slack/manifest", json!({ "appName": "x".repeat(36) }))
        .await
        .unwrap_err();
    assert!(
        matches!(bad, SlackTransportError::Failed { ref message, .. } if message == "appName must be 1-35 characters"),
        "{bad:?}"
    );
}
